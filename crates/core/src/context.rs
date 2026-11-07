use crate::RunId;
use crate::{ProjectId, Scope, SourceRevision, TaskId};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Scope of a persisted execution. Host is reserved for the fixed Hull lead seat.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunScope {
    Project(Scope),
    Host,
}

impl RunScope {
    #[must_use]
    pub const fn project(&self) -> Option<ProjectId> {
        match self {
            Self::Project(scope) => Some(scope.project()),
            Self::Host => None,
        }
    }

    #[must_use]
    pub const fn project_scope(&self) -> Option<&Scope> {
        match self {
            Self::Project(scope) => Some(scope),
            Self::Host => None,
        }
    }
}

impl From<Scope> for RunScope {
    fn from(scope: Scope) -> Self {
        Self::Project(scope)
    }
}

impl From<&Scope> for RunScope {
    fn from(scope: &Scope) -> Self {
        Self::Project(*scope)
    }
}

impl From<&RunScope> for RunScope {
    fn from(scope: &RunScope) -> Self {
        *scope
    }
}

impl Serialize for RunScope {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            Self::Project(scope) => scope.serialize(serializer),
            Self::Host => serde_json::json!({"kind": "host"}).serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for RunScope {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        if value.as_object().is_some_and(|object| {
            object.len() == 1
                && object.get("kind").and_then(serde_json::Value::as_str) == Some("host")
        }) {
            return Ok(Self::Host);
        }
        Scope::deserialize(value)
            .map(Self::Project)
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RunContext {
    pub run: RunId,
    pub task: TaskId,
    pub scope: Scope,
    pub owner: OwnerFence,
    pub sources: Vec<SourceRevision>,
}

impl RunContext {
    #[must_use]
    pub const fn new(
        run: RunId,
        task: TaskId,
        scope: Scope,
        owner: OwnerFence,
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
    pub owner: OwnerFence,
    pub sources: Vec<SourceRevision>,
}

impl HostRunContext {
    #[must_use]
    pub const fn new(run: RunId, owner: OwnerFence, sources: Vec<SourceRevision>) -> Self {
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
            owner: OwnerFence,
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

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct OwnerFence {
    pub seat: crate::SeatId,
    pub generation: crate::Generation,
}

impl OwnerFence {
    #[must_use]
    pub const fn new(seat: crate::SeatId, generation: crate::Generation) -> Self {
        Self { seat, generation }
    }
}

#[cfg(test)]
mod tests {
    use super::RunScope;
    use crate::{ProjectId, Scope};

    #[test]
    fn host_scope_has_an_explicit_marker_while_project_scope_keeps_legacy_json() {
        let project = Scope::new(ProjectId::new(), None, None).unwrap();

        assert_eq!(
            serde_json::to_string(&RunScope::Host).unwrap(),
            r#"{"kind":"host"}"#
        );
        assert_eq!(
            serde_json::from_str::<RunScope>(r#"{"kind":"host"}"#).unwrap(),
            RunScope::Host
        );
        assert_eq!(RunScope::Host.project(), None);
        assert_eq!(
            serde_json::to_string(&RunScope::Project(project)).unwrap(),
            serde_json::to_string(&project).unwrap()
        );
        assert_eq!(
            serde_json::from_str::<RunScope>(&serde_json::to_string(&project).unwrap()).unwrap(),
            RunScope::Project(project)
        );
    }
}
