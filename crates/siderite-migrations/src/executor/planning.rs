//! Migration ordering and statement rendering from the recorded project state.

use super::history::History;
#[cfg(feature = "mongodb")]
use super::mongodb;
use super::{Migrator, Res};
use crate::error::MigrationError;
use crate::loader::{MigrationGraph, is_applied};
use crate::migration::Migration;
use crate::operation::Operation;
use crate::schema_editor;
use crate::state::ProjectState;
#[cfg(feature = "mongodb")]
use siderite_orm::BackendKind;

impl Migrator<'_> {
    /// Ids that would be applied to reach `target` (`None` = all remaining).
    ///
    /// # Errors
    /// Checksum mismatch, unknown target, graph/state errors, or backend
    /// errors
    /// while reading the history table.
    pub async fn plan_forward(&self, target: Option<&str>) -> Res<Vec<String>> {
        let history = self.load_history().await?;
        self.verify_checksums(&history)?;
        self.forward_plan(&history, target)
    }
    /// Render `plan` to SQL, replaying project state from `history`.
    ///
    /// Returns the statements and the pre-plan state (callers feed it to
    /// `apply_one`, which advances it migration by migration so rendering
    /// and execution agree).
    pub(super) fn plan_sql(
        &self,
        history: &History,
        plan: &[String],
    ) -> Res<(Vec<String>, ProjectState)> {
        let state = replay(self.graph, history)?;
        let mut render = state.clone();
        let mut sql = Vec::new();
        if !history.table_exists {
            sql.push(self.history_definition()?);
        }
        for id in plan {
            let migration = self.require_migration(id)?;
            for op in &migration.operations {
                sql.extend(self.render_operation(&render, op)?);
                op.apply_to_state(&mut render)?;
            }
        }
        Ok((sql, state))
    }

    /// Render reverse SQL for `plan` from `history`.
    pub(super) fn rollback_sql(&self, history: &History, plan: &[String]) -> Res<Vec<String>> {
        let mut sql = Vec::new();
        for id in plan {
            let migration = self.require_migration(id)?;
            #[cfg(feature = "mongodb")]
            if self.kind() == BackendKind::MongoDb && !history.ids.contains(id) {
                return Err(MigrationError::state(format!(
                    "MongoDB migration `{id}` is recorded under its replaced \
                        ids; roll back with the original migration files"
                )));
            }
            let state_before = state_before_migration(self.graph, history, id)?;
            let (mut current, ops) = reverse_operations(migration, &state_before)?;
            for op in ops {
                sql.extend(self.render_operation(&current, &op)?);
                op.apply_to_state(&mut current)?;
            }
        }
        Ok(sql)
    }

    fn render_operation(&self, state: &ProjectState, operation: &Operation) -> Res<Vec<String>> {
        #[cfg(feature = "mongodb")]
        if self.kind() == BackendKind::MongoDb {
            return mongodb::render(self.db, state, operation);
        }
        schema_editor::render(self.kind(), operation, state)
    }

    pub(super) fn forward_plan(&self, history: &History, target: Option<&str>) -> Res<Vec<String>> {
        if let Some(id) = target
            && self.graph.get(id).is_none()
        {
            return Err(MigrationError::usage(format!("unknown migration `{id}`")));
        }
        let mut plan = Vec::new();
        for id in &self.graph.order {
            let migration = self.require_migration(id)?;
            if is_applied(migration, &history.ids) {
                if target == Some(id.as_str()) {
                    return Ok(plan);
                }
                continue;
            }
            plan.push(id.clone());
            if target == Some(id.as_str()) {
                break;
            }
        }
        if let Some(id) = target
            && !plan.iter().any(|p| p == id)
            && !history.ids.contains(id)
            && !self
                .graph
                .get(id)
                .is_some_and(|m| is_applied(m, &history.ids))
        {
            // Target is a replaced id: applying the squash (already in plan or
            // applied)
            // is enough; if the squash is not in the visible graph, error.
            if self.graph.replaced_by.contains_key(id) {
                return Ok(plan);
            }
            return Err(MigrationError::usage(format!(
                "migration `{id}` is not reachable from the current graph"
            )));
        }
        Ok(plan)
    }

    pub(super) fn rollback_plan(
        &self,
        history: &History,
        target: Option<&str>,
        steps: Option<u32>,
    ) -> Res<Vec<String>> {
        let applied_visible: Vec<String> = self
            .graph
            .order
            .iter()
            .filter(|id| {
                self.graph
                    .get(id)
                    .is_some_and(|m| is_applied(m, &history.ids))
            })
            .cloned()
            .collect();
        if let Some(n) = steps {
            let n = n as usize;
            let start = applied_visible.len().saturating_sub(n);
            let mut plan = applied_visible[start..].to_vec();
            plan.reverse();
            return Ok(plan);
        }
        let Some(target) = target else {
            return Err(MigrationError::usage(
                "rollback requires --steps N or a target id",
            ));
        };
        if !applied_visible.iter().any(|id| id == target) && !history.ids.contains(target) {
            return Err(MigrationError::usage(format!(
                "migration `{target}` is not applied"
            )));
        }
        // Unapply everything after `target` (target stays applied).
        let mut plan = Vec::new();
        let mut after = false;
        for id in &applied_visible {
            if after {
                plan.push(id.clone());
            }
            if id == target {
                after = true;
            }
        }
        plan.reverse();
        Ok(plan)
    }
}

fn replay(graph: &MigrationGraph, history: &History) -> Res<ProjectState> {
    let mut state = ProjectState::new();
    for id in &graph.order {
        let Some(migration) = graph.get(id) else {
            continue;
        };
        if !is_applied(migration, &history.ids) {
            continue;
        }
        for op in &migration.operations {
            op.apply_to_state(&mut state)?;
        }
    }
    Ok(state)
}

pub(super) fn state_before_migration(
    graph: &MigrationGraph,
    history: &History,
    id: &str,
) -> Res<ProjectState> {
    let mut state = ProjectState::new();
    for vis in &graph.order {
        if vis == id {
            break;
        }
        let Some(migration) = graph.get(vis) else {
            continue;
        };
        if !is_applied(migration, &history.ids) {
            continue;
        }
        for op in &migration.operations {
            op.apply_to_state(&mut state)?;
        }
    }
    Ok(state)
}

pub(super) fn reverse_operations(
    migration: &Migration,
    state_before: &ProjectState,
) -> Res<(ProjectState, Vec<Operation>)> {
    let mut snapshots = Vec::with_capacity(migration.operations.len());
    let mut current = state_before.clone();
    for op in &migration.operations {
        snapshots.push(current.clone());
        op.apply_to_state(&mut current)?;
    }
    let operations = migration
        .operations
        .iter()
        .zip(&snapshots)
        .rev()
        .map(|(op, snapshot)| {
            op.reverse(snapshot)
                .ok_or_else(|| MigrationError::Irreversible {
                    id: migration.id.clone(),
                    reason: format!("{} has no reverse", op.summary()),
                })
        })
        .collect::<Result<_, _>>()?;
    Ok((current, operations))
}
