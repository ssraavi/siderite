// `query_as!` validates `ModelMeta` even when field types match.
use siderite::orm::{
    FieldMeta, Model, ModelMeta, QueryError, Row, SqlType, Value,
};

struct Todo {
    id: i64,
}

static META: ModelMeta = ModelMeta {
    name: "Todo",
    table: "todos",
    fields: &[FieldMeta::new("id", "id", SqlType::Text)],
    many_to_many: &[],
    ordering: &[],
    indexes: &[],
    constraints: &[],
    managed: true,
};

impl Model for Todo {
    type Pk = i64;
    const META: &'static ModelMeta = &META;

    fn pk(&self) -> Self::Pk {
        self.id
    }

    fn set_pk(&mut self, value: Value) -> Result<(), QueryError> {
        let _ = value;
        Ok(())
    }

    fn is_unsaved(&self) -> bool {
        self.id == 0
    }

    fn to_values(&self) -> Vec<(&'static str, Value)> {
        Vec::new()
    }

    fn from_row(_row: &Row, _prefix: &str) -> Result<Self, QueryError> {
        Ok(Self { id: 0 })
    }
}

fn main() {
    let _ = siderite::query_as!(
        Todo,
        db = "sqlite_test",
        "SELECT id FROM todos WHERE id = ?",
        1_i64
    );
}
