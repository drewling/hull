use super::{
    Actor, AggregateId, CommandId, CommitReceipt, ContentHash, DomainEvent, EventCursor, MissionId,
    ProjectId, ProjectRelativePath, Scope, SeatId, SliceId, Store, StoreError, Timestamp,
    append_event, lifecycle, next_aggregate_version, normalize_project_name, parse_id,
    payload_hash, replay_receipt, save_receipt,
};
use hull_core::PodId;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ImportProjectDefinition {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub name: String,
    /// Canonical local root. This is local Store metadata, not part of the shared manifest.
    pub root: PathBuf,
    pub source_hash: ContentHash,
    /// Exact manifest bytes, persisted separately from the full source-graph digest.
    pub manifest_hash: ContentHash,
    pub project_lead_seat_id: SeatId,
    pub seats: Vec<ImportProjectDefinitionSeat>,
    pub pods: Vec<ImportProjectDefinitionPod>,
    pub missions: Vec<ImportProjectDefinitionMission>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ImportProjectDefinitionSeat {
    pub id: SeatId,
    pub name: String,
    pub role: String,
    pub instructions: super::SourceRevision,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ImportProjectDefinitionPod {
    pub id: PodId,
    pub name: String,
    pub members: Vec<SeatId>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ImportProjectDefinitionMission {
    pub id: MissionId,
    pub name: String,
    pub spec: Option<super::SourceRevision>,
    pub slices: Vec<ImportProjectDefinitionSlice>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ImportProjectDefinitionSlice {
    pub id: SliceId,
    pub name: String,
    pub spec: Option<super::SourceRevision>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ProjectDefinitionImportOutcome {
    Created(CommitReceipt),
    Unchanged,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PortableSourceReference {
    pub entity: PortableDefinitionEntity,
    pub source: super::SourceRevision,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum PortableDefinitionEntity {
    Seat(SeatId),
    Mission(MissionId),
    Slice(SliceId),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PortableProjectDefinitionSources {
    pub source_hash: ContentHash,
    /// `None` only for portable definitions imported before manifest hashes were persisted.
    pub manifest_hash: Option<ContentHash>,
    pub references: Vec<PortableSourceReference>,
}

#[derive(Serialize)]
// Keep this v1 payload stable. manifest_hash is persisted separately, not receipt identity.
struct ImportPayload<'a> {
    project: ProjectId,
    name: &'a str,
    root: &'a str,
    source_hash: &'a ContentHash,
    project_lead_seat_id: SeatId,
    seats: &'a [ImportProjectDefinitionSeat],
    pods: &'a [ImportProjectDefinitionPod],
    missions: &'a [ImportProjectDefinitionMission],
}

impl Store {
    /// Materializes a complete portable project definition in one local Store transaction.
    ///
    /// An existing project is a no-op only when its local root, source digest, and full authored
    /// graph match. Divergence is reported as a conflict and never partially merged.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid graph input, an existing-project conflict, a database failure,
    /// or a command ID already used with a different payload.
    #[allow(clippy::needless_pass_by_value)] // Store commands take ownership of their serialized payload.
    pub fn import_project_definition(
        &self,
        input: ImportProjectDefinition,
    ) -> Result<ProjectDefinitionImportOutcome, StoreError> {
        validate_definition(&input)?;
        let root_text = input.root.to_str().ok_or(StoreError::InvalidProjectRoot)?;
        let normalized_name = normalize_project_name(&input.name)?;
        let hash = payload_hash(
            "import_portable_project_definition.v1",
            &ImportPayload {
                project: input.project,
                name: &normalized_name,
                root: root_text,
                source_hash: &input.source_hash,
                project_lead_seat_id: input.project_lead_seat_id,
                seats: &input.seats,
                pods: &input.pods,
                missions: &input.missions,
            },
        )?;
        let created_at = Timestamp::now();
        let outcome = self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) =
                replay_receipt::<CommitReceipt>(&transaction, input.command_id, &hash)?
            {
                let outcome = if receipt.first_cursor.is_some() {
                    ProjectDefinitionImportOutcome::Created(receipt)
                } else {
                    ProjectDefinitionImportOutcome::Unchanged
                };
                return Ok(outcome);
            }
            if project_row_exists(&transaction, input.project)? {
                if project_matches(&transaction, &input, &normalized_name, root_text)? {
                    let receipt = CommitReceipt {
                        command_id: input.command_id,
                        first_cursor: None,
                        last_cursor: None,
                        task: None,
                        queue_item: None,
                    };
                    save_receipt(&transaction, &hash, &receipt)?;
                    transaction.commit()?;
                    return Ok(ProjectDefinitionImportOutcome::Unchanged);
                }
                return Err(StoreError::ProjectDefinitionConflict);
            }
            let root_in_use: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE root=?1)",
                [root_text],
                |row| row.get(0),
            )?;
            if root_in_use || any_graph_id_exists(&transaction, &input)? {
                return Err(StoreError::ProjectDefinitionConflict);
            }
            let (first_cursor, last_cursor) = insert_definition(
                &transaction,
                &input,
                &normalized_name,
                root_text,
                created_at,
            )?;
            let receipt = CommitReceipt {
                command_id: input.command_id,
                first_cursor: Some(first_cursor),
                last_cursor: Some(last_cursor),
                task: None,
                queue_item: None,
            };
            save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(ProjectDefinitionImportOutcome::Created(receipt))
        })?;
        Ok(outcome)
    }

    /// Reads the persisted portable source revision and entity references for Runtime use.
    ///
    /// # Errors
    ///
    /// Returns an error if the Store query fails or persisted source metadata is malformed.
    pub fn portable_project_definition_sources(
        &self,
        project: ProjectId,
    ) -> Result<Option<PortableProjectDefinitionSources>, StoreError> {
        self.with_connection(|connection| {
            let hashes: Option<(String, Option<String>)> = connection
                .query_row(
                    "SELECT source_hash,manifest_hash FROM portable_project_definitions WHERE project_id=?1",
                    [project.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((source_hash, manifest_hash)) = hashes else {
                return Ok(None);
            };
            let mut statement = connection.prepare(
                "SELECT entity_kind,entity_id,path,content_hash FROM portable_definition_sources WHERE project_id=?1 ORDER BY entity_kind,entity_id",
            )?;
            let references = statement
                .query_map([project.to_string()], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, String>(3)?))
                })?
                .map(|row| {
                    let (entity_kind, entity_id, path, content_hash) = row?;
                    let entity = match entity_kind.as_str() {
                        "seat" => PortableDefinitionEntity::Seat(parse_id(&entity_id)?),
                        "mission" => PortableDefinitionEntity::Mission(parse_id(&entity_id)?),
                        "slice" => PortableDefinitionEntity::Slice(parse_id(&entity_id)?),
                        _ => return Err(StoreError::MalformedRecord),
                    };
                    Ok(PortableSourceReference {
                        entity,
                        source: super::SourceRevision::new(
                            ProjectRelativePath::new(path).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                            ContentHash::new(content_hash).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                        ),
                    })
                })
                .collect::<Result<Vec<_>, StoreError>>()?;
            Ok(Some(PortableProjectDefinitionSources {
                source_hash: ContentHash::new(source_hash)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                manifest_hash: manifest_hash
                    .map(ContentHash::new)
                    .transpose()
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                references,
            }))
        })
    }
}

fn validate_definition(input: &ImportProjectDefinition) -> Result<(), StoreError> {
    if !input.root.is_absolute() || input.root.to_str().is_none() {
        return Err(StoreError::InvalidProjectRoot);
    }
    let mut seat_ids = HashSet::new();
    for seat in &input.seats {
        if !seat_ids.insert(seat.id)
            || !valid_name(&seat.name)
            || seat.role.trim().is_empty()
            || seat.role.chars().count() > 128
            || seat.role.chars().any(char::is_control)
        {
            return Err(StoreError::InvalidProjectDefinition);
        }
    }
    if input.seats.is_empty() || !seat_ids.contains(&input.project_lead_seat_id) {
        return Err(StoreError::InvalidProjectDefinition);
    }
    let mut pod_ids = HashSet::new();
    let mut pod_names = HashSet::new();
    let mut assigned_seats = HashSet::new();
    for pod in &input.pods {
        if !pod_ids.insert(pod.id) || !pod_names.insert(pod.name.as_str()) || !valid_name(&pod.name)
        {
            return Err(StoreError::InvalidProjectDefinition);
        }
        for seat in &pod.members {
            if !seat_ids.contains(seat) || !assigned_seats.insert(*seat) {
                return Err(StoreError::InvalidProjectDefinition);
            }
        }
    }
    let mut mission_ids = HashSet::new();
    let mut slice_ids = HashSet::new();
    for mission in &input.missions {
        if !mission_ids.insert(mission.id) || !valid_name(&mission.name) {
            return Err(StoreError::InvalidProjectDefinition);
        }
        for slice in &mission.slices {
            if !slice_ids.insert(slice.id) || !valid_name(&slice.name) {
                return Err(StoreError::InvalidProjectDefinition);
            }
        }
    }
    Ok(())
}

fn valid_name(value: &str) -> bool {
    !value.trim().is_empty() && value.chars().count() <= 128 && !value.chars().any(char::is_control)
}

fn project_row_exists(connection: &Connection, project: ProjectId) -> Result<bool, StoreError> {
    Ok(connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
        [project.to_string()],
        |row| row.get(0),
    )?)
}

fn any_graph_id_exists(
    transaction: &Transaction<'_>,
    input: &ImportProjectDefinition,
) -> Result<bool, StoreError> {
    for (table, id) in std::iter::once(("seats", input.project_lead_seat_id.to_string()))
        .chain(
            input
                .seats
                .iter()
                .map(|value| ("seats", value.id.to_string())),
        )
        .chain(
            input
                .pods
                .iter()
                .map(|value| ("pods", value.id.to_string())),
        )
        .chain(
            input
                .missions
                .iter()
                .map(|value| ("missions", value.id.to_string())),
        )
        .chain(
            input
                .missions
                .iter()
                .flat_map(|value| value.slices.iter())
                .map(|value| ("slices", value.id.to_string())),
        )
    {
        let sql = format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE id=?1)");
        if transaction.query_row(&sql, [id], |row| row.get::<_, bool>(0))? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn project_matches(
    transaction: &Transaction<'_>,
    input: &ImportProjectDefinition,
    normalized_name: &str,
    root: &str,
) -> Result<bool, StoreError> {
    let project: Option<(String, Option<String>, String, Option<String>)> = transaction
        .query_row(
            "SELECT name,root,lead_state,lead_seat_id FROM projects WHERE id=?1",
            [input.project.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((name, local_root, lead_state, lead_id)) = project else {
        return Ok(false);
    };
    if name != normalized_name
        || local_root.as_deref() != Some(root)
        || lead_state != "designated"
        || lead_id.as_deref() != Some(input.project_lead_seat_id.to_string().as_str())
    {
        return Ok(false);
    }
    let stored_hash: Option<(String, Option<String>)> = transaction
        .query_row(
            "SELECT source_hash,manifest_hash FROM portable_project_definitions WHERE project_id=?1",
            [input.project.to_string()],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional()?;
    if stored_hash.as_ref().map(|(hash, _)| hash.as_str()) != Some(input.source_hash.as_str())
        || stored_hash
            .as_ref()
            .and_then(|(_, hash)| hash.as_deref())
            .is_some_and(|hash| hash != input.manifest_hash.as_str())
    {
        return Ok(false);
    }
    if !seats_match(transaction, input)?
        || !pods_match(transaction, input)?
        || !missions_match(transaction, input)?
        || !sources_match(transaction, input)?
    {
        return Ok(false);
    }
    Ok(true)
}

fn seats_match(
    transaction: &Transaction<'_>,
    input: &ImportProjectDefinition,
) -> Result<bool, StoreError> {
    let actual = transaction
        .prepare("SELECT id,name,role,pod_id FROM seats WHERE project_id=?1")?
        .query_map([input.project.to_string()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if actual.len() != input.seats.len() {
        return Ok(false);
    }
    let expected_pods: HashMap<SeatId, PodId> = input
        .pods
        .iter()
        .flat_map(|pod| pod.members.iter().map(move |seat| (*seat, pod.id)))
        .collect();
    for (id, name, role, pod) in actual {
        let id = parse_id::<SeatId>(&id)?;
        let Some(expected) = input.seats.iter().find(|seat| seat.id == id) else {
            return Ok(false);
        };
        let expected_pod = expected_pods.get(&id).map(ToString::to_string);
        if name != expected.name || role != expected.role || pod != expected_pod {
            return Ok(false);
        }
    }
    Ok(true)
}

fn pods_match(
    transaction: &Transaction<'_>,
    input: &ImportProjectDefinition,
) -> Result<bool, StoreError> {
    let actual = transaction
        .prepare("SELECT id,name FROM pods WHERE project_id=?1")?
        .query_map([input.project.to_string()], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if actual.len() != input.pods.len() {
        return Ok(false);
    }
    Ok(actual.into_iter().all(|(id, name)| {
        parse_id::<PodId>(&id)
            .ok()
            .and_then(|id| input.pods.iter().find(|pod| pod.id == id))
            .is_some_and(|pod| pod.name == name)
    }))
}

fn missions_match(
    transaction: &Transaction<'_>,
    input: &ImportProjectDefinition,
) -> Result<bool, StoreError> {
    let actual_missions = transaction
        .prepare("SELECT id,name FROM missions WHERE project_id=?1")?
        .query_map([input.project.to_string()], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if actual_missions.len() != input.missions.len() {
        return Ok(false);
    }
    for (id, name) in actual_missions {
        let id = parse_id::<MissionId>(&id)?;
        let Some(expected) = input.missions.iter().find(|mission| mission.id == id) else {
            return Ok(false);
        };
        if name != expected.name {
            return Ok(false);
        }
        let actual_slices = transaction
            .prepare("SELECT id,name FROM slices WHERE project_id=?1 AND mission_id=?2")?
            .query_map(params![input.project.to_string(), id.to_string()], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        if actual_slices.len() != expected.slices.len() {
            return Ok(false);
        }
        for (slice_id, slice_name) in actual_slices {
            let slice_id = parse_id::<SliceId>(&slice_id)?;
            if !expected
                .slices
                .iter()
                .any(|slice| slice.id == slice_id && slice.name == slice_name)
            {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn sources_match(
    transaction: &Transaction<'_>,
    input: &ImportProjectDefinition,
) -> Result<bool, StoreError> {
    let mut expected = Vec::new();
    expected.extend(input.seats.iter().map(|seat| {
        (
            "seat".to_owned(),
            seat.id.to_string(),
            seat.instructions.clone(),
        )
    }));
    for mission in &input.missions {
        if let Some(spec) = &mission.spec {
            expected.push(("mission".to_owned(), mission.id.to_string(), spec.clone()));
        }
        for slice in &mission.slices {
            if let Some(spec) = &slice.spec {
                expected.push(("slice".to_owned(), slice.id.to_string(), spec.clone()));
            }
        }
    }
    let mut actual = transaction
        .prepare("SELECT entity_kind,entity_id,path,content_hash FROM portable_definition_sources WHERE project_id=?1")?
        .query_map([input.project.to_string()], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, String>(3)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    if actual.len() != expected.len() {
        return Ok(false);
    }
    actual.sort();
    expected.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    Ok(actual
        .iter()
        .zip(expected.iter())
        .all(|(actual, expected)| {
            actual.0 == expected.0
                && actual.1 == expected.1
                && actual.2 == expected.2.path.as_str()
                && actual.3 == expected.2.content_hash.as_str()
        }))
}

fn insert_definition(
    transaction: &Transaction<'_>,
    input: &ImportProjectDefinition,
    name: &str,
    root: &str,
    now: Timestamp,
) -> Result<(EventCursor, EventCursor), StoreError> {
    let sort_order: i64 = transaction.query_row(
        "SELECT COALESCE(MAX(sort_order)+1,0) FROM projects WHERE archived_at IS NULL",
        [],
        |row| row.get(0),
    )?;
    let scope = project_scope(input.project)?;
    let first = insert_project(transaction, input, name, root, sort_order, now, &scope)?;
    transaction.execute("INSERT INTO portable_project_definitions(project_id,source_hash,manifest_hash,manifest_version) VALUES(?1,?2,?3,1)", params![input.project.to_string(), input.source_hash.as_str(), input.manifest_hash.as_str()])?;
    for seat in &input.seats {
        insert_definition_seat(transaction, input, seat, now, &scope)?;
    }
    for pod in &input.pods {
        insert_definition_pod(transaction, input, pod, now, &scope)?;
    }
    for mission in &input.missions {
        insert_definition_mission(transaction, input, mission, &scope)?;
    }
    let last = designate_project_lead(transaction, input, &scope)?;
    Ok((first, last))
}

fn project_scope(project: ProjectId) -> Result<Scope, StoreError> {
    Scope::new(project, None, None)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

fn insert_project(
    transaction: &Transaction<'_>,
    input: &ImportProjectDefinition,
    name: &str,
    root: &str,
    sort_order: i64,
    now: Timestamp,
    scope: &Scope,
) -> Result<EventCursor, StoreError> {
    transaction.execute(
        "INSERT INTO projects(id,name,created_at,root,sort_order,lead_state,lead_seat_id) VALUES(?1,?2,?3,?4,?5,'uninitialized',NULL)",
        params![input.project.to_string(), name, timestamp_text(now), root, sort_order],
    )?;
    append_event(
        transaction,
        scope,
        AggregateId::Project(input.project),
        1,
        input.command_id,
        Actor::User,
        DomainEvent::ProjectCreated {
            name: name.to_owned(),
            root: Some(input.root.clone()),
        },
    )
}

fn insert_definition_seat(
    transaction: &Transaction<'_>,
    input: &ImportProjectDefinition,
    seat: &ImportProjectDefinitionSeat,
    now: Timestamp,
    scope: &Scope,
) -> Result<(), StoreError> {
    transaction.execute(
        "INSERT INTO seats(id,project_id,name,role,created_at) VALUES(?1,?2,?3,?4,?5)",
        params![
            seat.id.to_string(),
            input.project.to_string(),
            seat.name,
            seat.role,
            timestamp_text(now)
        ],
    )?;
    lifecycle::initialize_seat_lifecycle(transaction, input.project, seat.id, now)?;
    transaction.execute(
        "INSERT INTO seat_delivery_controls(project_id,seat_id,desired_policy,control_revision) VALUES(?1,?2,'automatic',0)",
        params![input.project.to_string(), seat.id.to_string()],
    )?;
    insert_source(
        transaction,
        input.project,
        "seat",
        &seat.id.to_string(),
        &seat.instructions,
    )?;
    append_event(
        transaction,
        scope,
        AggregateId::Seat(seat.id),
        1,
        input.command_id,
        Actor::User,
        DomainEvent::SeatCreated {
            seat: seat.id,
            name: seat.name.clone(),
            role: seat.role.clone(),
        },
    )?;
    Ok(())
}

fn insert_definition_pod(
    transaction: &Transaction<'_>,
    input: &ImportProjectDefinition,
    pod: &ImportProjectDefinitionPod,
    now: Timestamp,
    scope: &Scope,
) -> Result<(), StoreError> {
    transaction.execute(
        "INSERT INTO pods(id,project_id,name,created_at) VALUES(?1,?2,?3,?4)",
        params![
            pod.id.to_string(),
            input.project.to_string(),
            pod.name,
            timestamp_text(now)
        ],
    )?;
    append_event(
        transaction,
        scope,
        AggregateId::Pod(pod.id),
        1,
        input.command_id,
        Actor::User,
        DomainEvent::PodCreated {
            pod: pod.id,
            name: pod.name.clone(),
        },
    )?;
    for member in &pod.members {
        transaction.execute(
            "UPDATE seats SET pod_id=?3 WHERE project_id=?1 AND id=?2",
            params![
                input.project.to_string(),
                member.to_string(),
                pod.id.to_string()
            ],
        )?;
        append_event(
            transaction,
            scope,
            AggregateId::Seat(*member),
            2,
            input.command_id,
            Actor::User,
            DomainEvent::SeatPodChanged {
                seat: *member,
                pod: Some(pod.id),
            },
        )?;
    }
    Ok(())
}

fn insert_definition_mission(
    transaction: &Transaction<'_>,
    input: &ImportProjectDefinition,
    mission: &ImportProjectDefinitionMission,
    scope: &Scope,
) -> Result<(), StoreError> {
    transaction.execute(
        "INSERT INTO missions(id,project_id,name) VALUES(?1,?2,?3)",
        params![
            mission.id.to_string(),
            input.project.to_string(),
            mission.name
        ],
    )?;
    if let Some(spec) = &mission.spec {
        insert_source(
            transaction,
            input.project,
            "mission",
            &mission.id.to_string(),
            spec,
        )?;
    }
    append_event(
        transaction,
        scope,
        AggregateId::Mission(mission.id),
        1,
        input.command_id,
        Actor::User,
        DomainEvent::MissionCreated {
            mission: mission.id,
            name: mission.name.clone(),
            goal: None,
            done_condition: None,
        },
    )?;
    for slice in &mission.slices {
        transaction.execute(
            "INSERT INTO slices(id,project_id,mission_id,name) VALUES(?1,?2,?3,?4)",
            params![
                slice.id.to_string(),
                input.project.to_string(),
                mission.id.to_string(),
                slice.name
            ],
        )?;
        if let Some(spec) = &slice.spec {
            insert_source(
                transaction,
                input.project,
                "slice",
                &slice.id.to_string(),
                spec,
            )?;
        }
        append_event(
            transaction,
            scope,
            AggregateId::Slice(slice.id),
            1,
            input.command_id,
            Actor::User,
            DomainEvent::SliceCreated {
                mission: mission.id,
                slice: slice.id,
                name: slice.name.clone(),
            },
        )?;
    }
    Ok(())
}

fn designate_project_lead(
    transaction: &Transaction<'_>,
    input: &ImportProjectDefinition,
    scope: &Scope,
) -> Result<EventCursor, StoreError> {
    transaction.execute(
        "UPDATE projects SET lead_state='designated',lead_seat_id=?2 WHERE id=?1",
        params![
            input.project.to_string(),
            input.project_lead_seat_id.to_string()
        ],
    )?;
    let project_version =
        next_aggregate_version(transaction, "project", &input.project.to_string())?;
    append_event(
        transaction,
        scope,
        AggregateId::Project(input.project),
        project_version,
        input.command_id,
        Actor::User,
        DomainEvent::ProjectLeadDesignated {
            seat: input.project_lead_seat_id,
        },
    )?;
    let imported_version = project_version
        .checked_add(1)
        .ok_or(StoreError::MalformedRecord)?;
    let last = append_event(
        transaction,
        scope,
        AggregateId::Project(input.project),
        imported_version,
        input.command_id,
        Actor::User,
        DomainEvent::PortableProjectDefinitionImported {
            source_hash: input.source_hash.clone(),
        },
    )?;
    Ok(last)
}

fn insert_source(
    transaction: &Transaction<'_>,
    project: ProjectId,
    kind: &str,
    id: &str,
    source: &super::SourceRevision,
) -> Result<(), StoreError> {
    transaction.execute(
        "INSERT INTO portable_definition_sources(project_id,entity_kind,entity_id,path,content_hash) VALUES(?1,?2,?3,?4,?5)",
        params![project.to_string(), kind, id, source.path.as_str(), source.content_hash.as_str()],
    )?;
    Ok(())
}

fn timestamp_text(timestamp: Timestamp) -> String {
    timestamp
        .as_utc()
        .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
}

#[cfg(test)]
mod tests;
