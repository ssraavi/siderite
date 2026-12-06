use super::{QueueResult, Task, TaskId, TaskQueueError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(any(test, feature = "task-redis", feature = "task-rabbitmq"))]
use uuid::Uuid;

/// A task envelope shared by durable queue producers and workers.
#[derive(Debug, Deserialize, Serialize)]
pub struct TaskPayload {
    id: TaskId,
    name: String,
    payload: Value,
}

impl TaskPayload {
    /// Stable identifier shared by every delivery of this task.
    pub const fn id(&self) -> TaskId {
        self.id
    }

    /// Task type name, used to select the worker handler.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Decode the payload after checking its task type.
    ///
    /// # Errors
    /// Returns an error if the type name or payload does not match.
    pub fn decode<T: Task>(self) -> QueueResult<T> {
        if self.name != T::NAME {
            let msg = format!("expected {}, got {}", T::NAME, self.name);
            return Err(TaskQueueError::Payload(msg));
        }
        serde_json::from_value(self.payload).map_err(payload_error)
    }

    /// Read a serialized task envelope.
    ///
    /// # Errors
    /// Returns an error if the envelope is invalid.
    pub fn from_bytes(bytes: &[u8]) -> QueueResult<Self> {
        serde_json::from_slice(bytes).map_err(payload_error)
    }

    #[cfg(any(test, feature = "task-redis", feature = "task-rabbitmq"))]
    pub(super) fn encode<T: Task>(task: T) -> QueueResult<(TaskId, Vec<u8>)> {
        let id = TaskId(Uuid::new_v4());
        let payload = serde_json::to_value(task).map_err(payload_error)?;
        let envelope = Self {
            id,
            name: T::NAME.to_owned(),
            payload,
        };
        let bytes = serde_json::to_vec(&envelope).map_err(payload_error)?;
        Ok((id, bytes))
    }
}

fn payload_error(error: serde_json::Error) -> TaskQueueError {
    TaskQueueError::Payload(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Work(u32);

    impl Task for Work {
        const NAME: &'static str = "test.work";
    }

    #[derive(Serialize, Deserialize)]
    struct Other(u32);

    impl Task for Other {
        const NAME: &'static str = "test.other";
    }

    #[test]
    fn task_envelope_round_trips() -> QueueResult<()> {
        let (id, bytes) = TaskPayload::encode(Work(42))?;
        let payload = TaskPayload::from_bytes(&bytes)?;
        assert_eq!(payload.id(), id);
        assert_eq!(payload.name(), Work::NAME);
        assert_eq!(payload.decode::<Work>()?, Work(42));
        let redelivery = TaskPayload::from_bytes(&bytes)?;
        assert_eq!(redelivery.id(), id);
        assert_ne!(TaskPayload::encode(Work(42))?.0, id);
        assert!(matches!(
            redelivery.decode::<Other>(),
            Err(TaskQueueError::Payload(_))
        ));
        Ok(())
    }

    #[test]
    fn malformed_envelopes_and_payloads_are_rejected() -> QueueResult<()> {
        for bytes in [b"{".as_slice(), b"{}"] {
            assert!(matches!(
                TaskPayload::from_bytes(bytes),
                Err(TaskQueueError::Payload(_))
            ));
        }
        let (_, bytes) = TaskPayload::encode(Work(42))?;
        let mut payload = TaskPayload::from_bytes(&bytes)?;
        payload.payload = Value::Null;
        assert!(matches!(
            payload.decode::<Work>(),
            Err(TaskQueueError::Payload(_))
        ));
        Ok(())
    }
}
