use crate::RunId;
use crate::{Scope, SeatId, SourceRevision, TaskId};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Scope marker stored for the project-free Hull lead execution.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunScope {
    Host,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RunContext {
    pub run: RunId,
    pub task: TaskId,
    pub scope: Scope,
    pub owner: SeatId,
    pub sources: Vec<SourceRevision>,
}

impl RunContext {
    #[must_use]
    pub const fn new(
        run: RunId,
        task: TaskId,
        scope: Scope,
        owner: SeatId,
        sources: Vec<SourceRevision>,
    ) -> Self {
        Self {
            run,
            task,
            scope,
            owner,
            sources,
        }
    }
}

/// Persisted execution context for the project-free Hull lead.
///
/// This type cannot carry a project or task. Its serialized form includes the explicit Host marker
/// used by Store constraints and the shared event log.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostRunContext {
    pub run: RunId,
    pub owner: SeatId,
    pub sources: Vec<SourceRevision>,
}

impl HostRunContext {
    #[must_use]
    pub const fn new(run: RunId, owner: SeatId, sources: Vec<SourceRevision>) -> Self {
        Self {
            run,
            owner,
            sources,
        }
    }

    #[must_use]
    pub const fn scope(&self) -> RunScope {
        RunScope::Host
    }
}

impl Serialize for HostRunContext {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        use serde::ser::SerializeStruct;

        let mut context = serializer.serialize_struct("HostRunContext", 5)?;
        context.serialize_field("run", &self.run)?;
        context.serialize_field("task", &Option::<TaskId>::None)?;
        context.serialize_field("scope", &RunScope::Host)?;
        context.serialize_field("owner", &self.owner)?;
        context.serialize_field("sources", &self.sources)?;
        context.end()
    }
}

impl<'de> Deserialize<'de> for HostRunContext {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct PersistedHostRunContext {
            run: RunId,
            task: Option<TaskId>,
            scope: RunScope,
            owner: SeatId,
            sources: Vec<SourceRevision>,
        }

        let persisted = PersistedHostRunContext::deserialize(deserializer)?;
        if persisted.task.is_some() || persisted.scope != RunScope::Host {
            return Err(serde::de::Error::custom("not a Host run context"));
        }
        Ok(Self {
            run: persisted.run,
            owner: persisted.owner,
            sources: persisted.sources,
        })
    }
}

/// Provider-neutral identity for the approved route used by one persisted attempt.
///
/// `source_revision` pins the configuration source used to resolve the route. The credential
/// field is an opaque reference only and must never contain credential material.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AttemptRouteSnapshot {
    pub provider: String,
    pub route: String,
    pub model: String,
    pub source_revision: SourceRevision,
    pub credential_ref: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::RunScope;

    #[test]
    fn host_scope_has_an_explicit_marker() {
        assert_eq!(
            serde_json::to_string(&RunScope::Host).unwrap(),
            r#"{"kind":"host"}"#
        );
        assert_eq!(
            serde_json::from_str::<RunScope>(r#"{"kind":"host"}"#).unwrap(),
            RunScope::Host
        );
    }
}
