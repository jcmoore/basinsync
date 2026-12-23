//! Who may do what: API keys, their grants, and the numbered changes to both.
//!
//! A [`Directory`] is what a prefix of the changes leaves. The Basin journals each
//! change before the Jet does, but it takes effect in the Jet first, so an [`Auth`]
//! holds both the changes in effect and those only journaled.
use crate::{event, flexbuffer, reservoir::Reservoir, turso};
use anyhow::{Context, Result, ensure};
use atomicfga_check::{
    Semantics,
    api::Fga,
    store::{Store, StoreMut},
};
use bytes::Bytes;
use num_bigint::BigUint;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{Arc, LazyLock, Mutex},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::sync::watch;
use turso_core::{Connection, Value as Cell};

pub const ID: &str = "auth.turso";
pub const COMMAND: &str = "sts/0/databasin/authintent";
/// The most grants one change may write or delete.
pub const MAX_GRANTS: usize = 100;
/// The one store and authorization model, by the ULID they share.
pub const FIXED: &str = "00000000000000000000000001";
const MODEL_ID: &str = "authorization_model_id";
/// The bucket's Datashed, which has every Flow.
pub const DATASHED: &str = "datashed:default";
/// Decisions to remember for each directory.
const REMEMBERED: usize = 1 << 16;

/// Each Reservoir's own copy.
pub fn schema(reservoir: Reservoir) -> String {
    let owner = reservoir.name();
    format!(
        "CREATE TABLE {owner} (id INTEGER PRIMARY KEY CHECK (id = 1), milestone TEXT NOT NULL); INSERT INTO {owner} VALUES (1, '0'); CREATE TABLE auth_state (id INTEGER PRIMARY KEY CHECK (id = 1), number INTEGER NOT NULL); CREATE TABLE api_keys (id TEXT PRIMARY KEY NOT NULL, verifier TEXT NOT NULL UNIQUE, name TEXT NOT NULL, attributes TEXT NOT NULL, expires TEXT, disabled INTEGER NOT NULL); CREATE TABLE grants (object TEXT NOT NULL, relation TEXT NOT NULL, user TEXT NOT NULL, PRIMARY KEY (object, relation, user)); INSERT INTO auth_state VALUES (1, 0);"
    )
}

fn direct(kind: &str) -> Value {
    json!({ "directly_related_user_types": [{ "type": kind }] })
}
/// `[key] or ${relation}…`
fn union(others: &[Value]) -> Value {
    let child = [json!({ "this": {} })]
        .into_iter()
        .chain(others.iter().cloned());
    json!({ "union": { "child": child.collect::<Vec<_>>() } })
}
/// The model that every decision follows, in OpenFGA's JSON.
pub static MODEL: LazyLock<Value> = LazyLock::new(|| {
    let own = |relation: &str| json!({ "computedUserset": { "relation": relation } });
    let from = |relation: &str| {
        json!({ "tupleToUserset": {
            "tupleset": { "relation": "datashed" },
            "computedUserset": { "relation": relation },
        } })
    };
    let keys = |relations: &[&str]| -> Value {
        let related = relations.iter().map(|r| ((*r).to_owned(), direct("key")));
        related.collect::<serde_json::Map<_, _>>().into()
    };
    let mut related = keys(&["writer", "appender", "reader"]);
    related["datashed"] = direct("datashed");
    json!({
        "id": FIXED,
        "schema_version": "1.1",
        "type_definitions": [
            { "type": "key" },
            {
                "type": "datashed",
                "relations": {
                    "admin": { "this": {} },
                    "writer": union(&[own("admin")]),
                    "appender": union(&[own("writer")]),
                    "reader": union(&[own("writer")]),
                },
                "metadata": { "relations": keys(&["admin", "writer", "appender", "reader"]) },
            },
            {
                "type": "flow",
                "relations": {
                    "datashed": { "this": {} },
                    "writer": union(&[from("writer")]),
                    "appender": union(&[own("writer"), from("appender")]),
                    "reader": union(&[own("writer"), from("reader")]),
                },
                "metadata": { "relations": related },
            },
        ],
    })
});
/// The evaluator reads the names that the HTTP API gives in camel case as Protobuf's.
static MODEL_BYTES: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let model = MODEL.to_string();
    let model = model.replace("computedUserset", "computed_userset");
    let model = model.replace("tupleToUserset", "tuple_to_userset");
    model.into_bytes()
});
/// It holds only the compiled model.
static FGA: LazyLock<Fga> = LazyLock::new(Fga::default);

/// What a client presented, by hashes of it.
#[derive(Clone, PartialEq, Eq)]
pub struct Presented {
    digest: String,
    verifier: String,
}
impl Presented {
    pub fn new(credential: &str) -> Self {
        Self::hashed(event::digest(credential.as_bytes()))
    }
    /// From another server, which was presented the credential itself.
    pub fn from_digest(digest: &str) -> Result<Self> {
        ensure!(is_hex(digest, 96), "invalid key digest");
        Ok(Self::hashed(digest.into()))
    }
    fn hashed(digest: String) -> Self {
        let verifier = event::digest(format!("sts/0/databasin/api-key:{digest}").as_bytes());
        Self { digest, verifier }
    }
    /// What to pass to another server, which takes it for the credential. Store
    /// `verifier` instead.
    pub fn digest(&self) -> &str {
        &self.digest
    }
    /// What to store, which nobody can present.
    pub fn verifier(&self) -> &str {
        &self.verifier
    }
}
impl std::fmt::Debug for Presented {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Presented({})", self.verifier)
    }
}

fn is_hex(text: &str, length: usize) -> bool {
    text.len() == length
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A new key's id and the whole key.
pub fn mint() -> Result<(String, String)> {
    let mut random = [0u8; 40];
    getrandom::fill(&mut random).map_err(|error| anyhow::anyhow!("no randomness: {error}"))?;
    let hex: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let (id, secret) = hex.split_at(16);
    Ok((id.into(), format!("bsk_{id}_{secret}")))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthKey {
    pub attributes: BTreeMap<String, String>,
    pub disabled: bool,
    pub expires: Option<String>,
    pub name: String,
    pub verifier: String,
}
impl AuthKey {
    fn validate(&self) -> Result<()> {
        let short = |text: &str, limit: usize| text.chars().count() <= limit;
        ensure!(
            !self.name.is_empty() && short(&self.name, 128),
            "name must have 1 to 128 characters"
        );
        ensure!(
            self.attributes.len() <= 32,
            "more than 32 attributes on one key"
        );
        ensure!(
            (self.attributes.iter())
                .all(|(name, value)| !name.is_empty() && short(name, 256) && short(value, 256)),
            "attributes must have names, and at most 256 characters in each name and value"
        );
        if let Some(expires) = &self.expires {
            OffsetDateTime::parse(expires, &Rfc3339).context("expires must be an RFC 3339 time")?;
        }
        ensure!(is_hex(&self.verifier, 96), "invalid key verifier");
        Ok(())
    }
    fn works(&self, now: OffsetDateTime) -> bool {
        let unexpired = self.expires.as_ref().is_none_or(|expires| {
            OffsetDateTime::parse(expires, &Rfc3339).is_ok_and(|expires| now < expires)
        });
        !self.disabled && unexpired
    }
}

/// An OpenFGA tuple.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Grant {
    pub object: String,
    pub relation: String,
    pub user: String,
}
impl Grant {
    /// The id of the key it is for, if the model allows it.
    fn key(&self) -> Result<&str> {
        let relations: &[&str] = match self.object.strip_prefix("flow:") {
            Some(flow) => {
                event::valid_flow(flow)?;
                &["writer", "appender", "reader"]
            }
            None => {
                ensure!(self.object == DATASHED, "no such object: {:?}", self.object);
                &["admin", "writer", "appender", "reader"]
            }
        };
        ensure!(
            relations.contains(&self.relation.as_str()),
            "{:?} has no relation {:?} to grant",
            self.object,
            self.relation
        );
        let id = self.user.strip_prefix("key:");
        id.filter(|id| is_hex(id, 16))
            .with_context(|| format!("not a key: {:?}", self.user))
    }
}

/// One numbered change, whose exact bytes both Timelines carry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Intent {
    pub number: u64,
    pub change: Change,
    bytes: Bytes,
}
/// `deletes`, then `keys`, then `writes`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Change {
    /// New or changed keys by id. `None` deletes one.
    pub keys: BTreeMap<String, Option<AuthKey>>,
    pub deletes: Vec<Grant>,
    pub writes: Vec<Grant>,
}
impl Change {
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty() && self.deletes.is_empty() && self.writes.is_empty()
    }
}
type Triple = (String, String, String);
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    deletes: Vec<Triple>,
    keys: BTreeMap<String, Option<AuthKey>>,
    number: u64,
    writes: Vec<Triple>,
}
impl Intent {
    pub fn new(number: u64, change: Change) -> Result<Self> {
        let triples = |grants: &[Grant]| {
            let grants = grants.iter().cloned();
            grants.map(|g| (g.object, g.relation, g.user)).collect()
        };
        let wire = Wire {
            deletes: triples(&change.deletes),
            keys: change.keys.clone(),
            number,
            writes: triples(&change.writes),
        };
        let bytes = flexbuffer::command(COMMAND, &wire, &[])?.into();
        Ok(Self {
            number,
            change,
            bytes,
        })
    }
    pub fn decode(bytes: impl Into<Bytes>) -> Result<Self> {
        let bytes = bytes.into();
        let query = event::tuple(&bytes)?;
        ensure!(query.index(2)?.get_str()? == COMMAND, "not an authintent");
        let wire = Wire::deserialize(query.index(3)?)?;
        let grants = |triples: Vec<Triple>| {
            let grants = triples.into_iter().map(|(object, relation, user)| Grant {
                object,
                relation,
                user,
            });
            grants.collect()
        };
        Ok(Self {
            number: wire.number,
            change: Change {
                keys: wire.keys,
                deletes: grants(wire.deletes),
                writes: grants(wire.writes),
            },
            bytes,
        })
    }
    pub fn bytes(&self) -> &Bytes {
        &self.bytes
    }
}

/// What the changes through `number` leave.
#[derive(Debug, Default)]
pub struct Directory {
    pub number: u64,
    /// The last of its Reservoir's Milestones to change it.
    pub milestone: BigUint,
    keys: BTreeMap<String, AuthKey>,
    ids: HashMap<String, String>,
    grants: BTreeSet<Grant>,
    decisions: Mutex<HashMap<(String, &'static str, String), bool>>,
}
impl PartialEq for Directory {
    fn eq(&self, other: &Self) -> bool {
        (self.number, &self.milestone) == (other.number, &other.milestone)
            && self.keys == other.keys
            && self.grants == other.grants
    }
}
impl Directory {
    pub fn keys(&self) -> &BTreeMap<String, AuthKey> {
        &self.keys
    }
    pub fn grants(&self) -> &BTreeSet<Grant> {
        &self.grants
    }
    pub fn grants_of(&self, id: &str) -> Vec<Grant> {
        let user = format!("key:{id}");
        let grants = self.grants.iter().filter(|grant| grant.user == user);
        grants.cloned().collect()
    }

    /// This after `change`, or why it can't be made.
    pub fn after(&self, change: &Change, milestone: &BigUint) -> Result<Self> {
        ensure!(!change.is_empty(), "an empty change");
        let mut next = Self {
            number: self.number.checked_add(1).context("too many changes")?,
            milestone: milestone.clone(),
            keys: self.keys.clone(),
            ids: self.ids.clone(),
            grants: self.grants.clone(),
            decisions: Mutex::default(),
        };
        for grant in &change.deletes {
            ensure!(next.grants.remove(grant), "no such grant: {grant:?}");
        }
        for (id, key) in &change.keys {
            ensure!(is_hex(id, 16), "invalid key id");
            if let Some(old) = next.keys.remove(id) {
                next.ids.remove(&old.verifier);
            } else {
                ensure!(key.is_some(), "no such key: {id}");
            }
            if let Some(key) = key {
                key.validate()?;
                let other = next.ids.insert(key.verifier.clone(), id.clone());
                ensure!(other.is_none(), "two keys with one verifier");
                next.keys.insert(id.clone(), key.clone());
            }
        }
        for grant in &change.writes {
            grant.key()?;
            ensure!(next.grants.insert(grant.clone()), "granted: {grant:?}");
        }
        for (id, key) in &change.keys {
            ensure!(
                key.is_some() || next.grants_of(id).is_empty(),
                "key {id} is deleted before its grants"
            );
        }
        for grant in &change.writes {
            ensure!(
                next.keys.contains_key(grant.key()?),
                "no such key: {:?}",
                grant.user
            );
        }
        Ok(next)
    }
    fn follow(&self, intent: &Intent, milestone: &BigUint) -> Result<Self> {
        ensure!(
            intent.number == self.number + 1,
            "authintent {} does not follow {}",
            intent.number,
            self.number
        );
        self.after(&intent.change, milestone)
    }

    /// The id of `key`, if it works now.
    pub fn admits(&self, key: &Presented, now: OffsetDateTime) -> Option<&str> {
        let id = self.ids.get(key.verifier())?;
        self.keys.get(id)?.works(now).then_some(id.as_str())
    }
    /// Whether key `id` has `relation` to `object`. What can't be decided is refused.
    pub fn allows(&self, id: &str, relation: &'static str, object: &str) -> bool {
        let question = (id.to_owned(), relation, object.to_owned());
        if let Some(known) = self.decisions.lock().unwrap().get(&question) {
            return *known;
        }
        let request = json!({
            "tuple_key": { "user": format!("key:{id}"), "relation": relation, "object": object },
        });
        let answer = self.check(&request);
        let allowed = answer["allowed"] == json!(true);
        if answer.get("allowed").is_none() {
            tracing::error!(%answer, relation, object, "authorization check failed");
        } else {
            let mut decisions = self.decisions.lock().unwrap();
            if decisions.len() >= REMEMBERED {
                decisions.clear();
            }
            decisions.insert(question, allowed);
        }
        allowed
    }
    /// Answer an OpenFGA `Check`.
    pub fn check(&self, request: &Value) -> Value {
        FGA.check(
            self,
            FIXED,
            named(request).to_string().as_bytes(),
            Semantics::Canonical,
        )
    }
    /// What an OpenFGA `Write` would change, or OpenFGA's error.
    pub fn plan(&self, request: &Value) -> Result<Change, Value> {
        let draft = Draft {
            base: self,
            change: RefCell::default(),
        };
        let answer = FGA.write(&draft, FIXED, named(request).to_string().as_bytes());
        match answer == json!({}) {
            true => Ok(draft.change.into_inner()),
            false => Err(answer),
        }
    }

    /// The state in `auth.turso`.
    pub fn load(conn: &Arc<Connection>) -> Result<Self> {
        let owner = turso::owner(conn)?.name();
        let mut directory = Self::default();
        turso::rows(
            conn,
            &format!("SELECT number, milestone FROM auth_state JOIN {owner} USING (id)"),
            |row| {
                directory.number = u64::try_from(row.get::<i64>(0)?)?;
                directory.milestone = row.get::<String>(1)?.parse()?;
                Ok(())
            },
        )?;
        turso::rows(
            conn,
            "SELECT id, verifier, name, attributes, expires, disabled FROM api_keys",
            |row| {
                let id: String = row.get(0)?;
                let key = AuthKey {
                    verifier: row.get(1)?,
                    name: row.get(2)?,
                    attributes: serde_json::from_str(&row.get::<String>(3)?)?,
                    expires: match row.get_value(4) {
                        Cell::Null => None,
                        _ => Some(row.get(4)?),
                    },
                    disabled: row.get::<i64>(5)? != 0,
                };
                directory.ids.insert(key.verifier.clone(), id.clone());
                directory.keys.insert(id, key);
                Ok(())
            },
        )?;
        turso::rows(conn, "SELECT object, relation, user FROM grants", |row| {
            directory.grants.insert(Grant {
                object: row.get(0)?,
                relation: row.get(1)?,
                user: row.get(2)?,
            });
            Ok(())
        })?;
        Ok(directory)
    }
}

/// `request` with the one model that it means if it names none.
fn named(request: &Value) -> Value {
    let mut request = request.clone();
    let unnamed = |id: Option<&Value>| id.is_none_or(|id| id.is_null() || id == "");
    if unnamed(request.get(MODEL_ID))
        && let Some(fields) = request.as_object_mut()
    {
        fields.insert(MODEL_ID.into(), FIXED.into());
    }
    request
}
fn implicit(object: &str, relation: &str) -> bool {
    relation == "datashed" && object.starts_with("flow:")
}
type Stored<T> = Result<T, String>;
/// Values are conditions, and no grant has one.
impl Store for Directory {
    fn tuple(&self, _: &str, object: &str, relation: &str, user: &str) -> Stored<Option<Vec<u8>>> {
        let found = if implicit(object, relation) {
            user == DATASHED
        } else {
            self.grants.contains(&Grant {
                object: object.into(),
                relation: relation.into(),
                user: user.into(),
            })
        };
        Ok(found.then(Vec::new))
    }
    fn tuples(&self, _: &str, object: &str, relation: &str) -> Stored<Vec<(String, Vec<u8>)>> {
        if implicit(object, relation) {
            return Ok(vec![(DATASHED.into(), vec![])]);
        }
        let first = Grant {
            object: object.into(),
            relation: relation.into(),
            user: String::new(),
        };
        let found = self.grants.range(first..);
        Ok(found
            .take_while(|grant| grant.object == object && grant.relation == relation)
            .map(|grant| (grant.user.clone(), vec![]))
            .collect())
    }
    fn model(&self, _: &str, id: &str) -> Stored<Option<Vec<u8>>> {
        Ok((id == FIXED).then(|| MODEL_BYTES.clone()))
    }
    fn latest_model(&self, _: &str) -> Stored<Option<(String, Vec<u8>)>> {
        Ok(Some((FIXED.into(), MODEL_BYTES.clone())))
    }
}

/// Records what a `Write` would do. It reads all it needs before it does any.
struct Draft<'a> {
    base: &'a Directory,
    change: RefCell<Change>,
}
impl Store for Draft<'_> {
    fn tuple(
        &self,
        store: &str,
        object: &str,
        relation: &str,
        user: &str,
    ) -> Stored<Option<Vec<u8>>> {
        self.base.tuple(store, object, relation, user)
    }
    fn tuples(&self, store: &str, object: &str, relation: &str) -> Stored<Vec<(String, Vec<u8>)>> {
        self.base.tuples(store, object, relation)
    }
    fn model(&self, store: &str, id: &str) -> Stored<Option<Vec<u8>>> {
        self.base.model(store, id)
    }
    fn latest_model(&self, store: &str) -> Stored<Option<(String, Vec<u8>)>> {
        self.base.latest_model(store)
    }
}
impl StoreMut for Draft<'_> {
    fn put_tuple(
        &self,
        _: &str,
        object: &str,
        relation: &str,
        user: &str,
        condition: &[u8],
    ) -> Stored<()> {
        if !condition.is_empty() {
            return Err("conditions are not supported".into());
        }
        self.change.borrow_mut().writes.push(Grant {
            object: object.into(),
            relation: relation.into(),
            user: user.into(),
        });
        Ok(())
    }
    fn delete_tuple(&self, _: &str, object: &str, relation: &str, user: &str) -> Stored<()> {
        self.change.borrow_mut().deletes.push(Grant {
            object: object.into(),
            relation: relation.into(),
            user: user.into(),
        });
        Ok(())
    }
    fn put_model(&self, _: &str, _: &str, _: &[u8]) -> Stored<()> {
        Err("the model is fixed".into())
    }
}

/// Bind text, or null, in order from the first parameter, and run.
fn run(conn: &Arc<Connection>, sql: &str, values: impl IntoIterator<Item = Cell>) -> Result<()> {
    let mut statement = conn.prepare(sql)?;
    for (index, value) in values.into_iter().enumerate() {
        statement.bind_at((index + 1).try_into()?, value)?;
    }
    statement.run_ignore_rows()?;
    Ok(())
}
fn text(text: &str) -> Cell {
    Cell::build_text(text.to_owned())
}

/// Make `intents` in `auth.turso`. Each must already have been checked.
pub(crate) fn store(conn: &Arc<Connection>, intents: &[Intent]) -> Result<()> {
    let grant = |g: &Grant| [text(&g.object), text(&g.relation), text(&g.user)];
    for intent in intents {
        for deleted in &intent.change.deletes {
            run(
                conn,
                "DELETE FROM grants WHERE object = ?1 AND relation = ?2 AND user = ?3",
                grant(deleted),
            )?;
        }
        for (id, key) in &intent.change.keys {
            run(conn, "DELETE FROM api_keys WHERE id = ?1", [text(id)])?;
            let Some(key) = key else { continue };
            run(
                conn,
                "INSERT INTO api_keys (id, verifier, name, attributes, expires, disabled) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                [
                    text(id),
                    text(&key.verifier),
                    text(&key.name),
                    text(&serde_json::to_string(&key.attributes)?),
                    key.expires.as_deref().map_or(Cell::Null, text),
                    Cell::from_i64(key.disabled.into()),
                ],
            )?;
        }
        for written in &intent.change.writes {
            run(
                conn,
                "INSERT INTO grants (object, relation, user) VALUES (?1, ?2, ?3)",
                grant(written),
            )?;
        }
        run(
            conn,
            "UPDATE auth_state SET number = ?1 WHERE id = 1",
            [Cell::from_i64(intent.number.try_into()?)],
        )?;
    }
    Ok(())
}

/// Record `intents` in the Basin's `authintents`, not yet confirmed.
pub(crate) fn journal(conn: &Arc<Connection>, intents: &[Intent]) -> Result<()> {
    for intent in intents {
        run(
            conn,
            "INSERT INTO authintents (number, command) VALUES (?1, ?2)",
            [
                Cell::from_i64(intent.number.try_into()?),
                Cell::from_blob(intent.bytes.to_vec()),
            ],
        )?;
    }
    Ok(())
}
/// Record which Jet Milestone had the intents through `number`.
pub(crate) fn confirm(conn: &Arc<Connection>, number: u64, milestone: &str) -> Result<()> {
    run(
        conn,
        "UPDATE authintents SET confirmed = ?1 WHERE confirmed IS NULL AND number <= ?2",
        [text(milestone), Cell::from_i64(number.try_into()?)],
    )
}
/// The Basin's intents after `number`, up to `limit`, with their confirmations.
pub fn journaled(
    conn: &Arc<Connection>,
    number: u64,
    limit: usize,
) -> Result<Vec<(Intent, Option<String>)>> {
    let mut intents = vec![];
    turso::rows(
        conn,
        &format!(
            "SELECT command, confirmed, number FROM authintents WHERE number > {number} ORDER BY number LIMIT {limit}"
        ),
        |row| {
            let Cell::Blob(command) = row.get_value(0) else {
                anyhow::bail!("an authintent that is no blob");
            };
            let intent = Intent::decode(command.to_vec())?;
            ensure!(
                i64::try_from(intent.number)? == row.get::<i64>(2)?,
                "misnumbered authintent"
            );
            let confirmed = match row.get_value(1) {
                Cell::Null => None,
                _ => Some(row.get::<String>(1)?),
            };
            intents.push((intent, confirmed));
            Ok(())
        },
    )?;
    Ok(intents)
}

/// What a Reservoir's prefix says of who may do what.
#[derive(Clone, Debug, Default)]
pub struct Auth {
    /// What requests are decided by.
    pub effect: Arc<Directory>,
    /// With the Basin's intents that no Jet is known to have too.
    pub tentative: Arc<Directory>,
}
impl PartialEq for Auth {
    fn eq(&self, other: &Self) -> bool {
        (self.effect.number, self.tentative.number) == (other.effect.number, other.tentative.number)
    }
}
impl Eq for Auth {}
impl Auth {
    /// Journal `intents`, and put the changes through `effective` in effect.
    /// `tentative` intents that were journaled before are in `pending`.
    pub(crate) fn advance(
        &self,
        intents: &[Intent],
        effective: &[Intent],
        milestone: &BigUint,
    ) -> Result<Self> {
        let follow = |from: &Arc<Directory>, intents: &[Intent]| {
            intents.iter().try_fold(from.clone(), |directory, intent| {
                Ok::<_, anyhow::Error>(Arc::new(directory.follow(intent, milestone)?))
            })
        };
        let tentative = follow(&self.tentative, intents)?;
        let effect = follow(&self.effect, effective)?;
        ensure!(
            effect.number <= tentative.number,
            "a change in effect before it was journaled"
        );
        // Most changes leave nothing pending, so keep one copy.
        let tentative = match effect.number == tentative.number {
            true => effect.clone(),
            false => tentative,
        };
        Ok(Self { effect, tentative })
    }
    /// From a Reservoir's databases, where `default` is the Basin's.
    pub(crate) fn load(
        auth: Option<&Arc<Connection>>,
        default: Option<&Arc<Connection>>,
    ) -> Result<Self> {
        let effect = Arc::new(auth.map(Directory::load).transpose()?.unwrap_or_default());
        let mut tentative = effect.clone();
        if let Some(default) = default {
            for (intent, confirmed) in journaled(default, effect.number, usize::MAX >> 1)? {
                ensure!(confirmed.is_none(), "a confirmed change is not in effect");
                tentative = Arc::new(tentative.follow(&intent, &BigUint::ZERO)?);
            }
        }
        Ok(Self { effect, tentative })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Unauthenticated,
    Forbidden,
}
impl Refusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::Unauthenticated => "unauthenticated",
            Self::Forbidden => "forbidden",
        }
    }
    pub fn message(self) -> &'static str {
        match self {
            Self::Unauthenticated => "present an API key that works",
            Self::Forbidden => "this API key has no grant for that",
        }
    }
}

/// How one Reservoir's server decides who may do what.
#[derive(Clone, Default)]
pub struct Gate {
    root: Option<Presented>,
    /// The Basin half beside a Jet, which may have changes the Jet does not yet.
    basin: Option<watch::Receiver<crate::timeline::Prefix>>,
}
impl Gate {
    /// `root` is the first administrator's key.
    pub fn new(root: Option<&str>) -> Result<Self> {
        ensure!(
            root.is_none_or(|key| key.chars().count() >= 32),
            "BASINSYNC_ADMIN_KEY must have at least 32 characters"
        );
        Ok(Self {
            root: root.map(Presented::new),
            basin: None,
        })
    }
    pub fn beside(&self, basin: watch::Receiver<crate::timeline::Prefix>) -> Self {
        Self {
            root: self.root.clone(),
            basin: Some(basin),
        }
    }
    /// Whether requests need a key.
    pub fn on(&self, auth: &Auth) -> bool {
        self.root.is_some()
            || auth.tentative.number > 0
            || (self.basin.as_ref()).is_some_and(|basin| basin.borrow().auth().tentative.number > 0)
    }
    /// Whether `key` is one that works.
    pub fn admits(&self, auth: &Auth, key: Option<&Presented>) -> bool {
        !self.on(auth)
            || key.is_some_and(|key| {
                self.root.as_ref() == Some(key)
                    || (auth.effect)
                        .admits(key, OffsetDateTime::now_utc())
                        .is_some()
            })
    }
    /// Decide by the changes in effect whether `key` has each relation to its object.
    pub fn decide<'a>(
        &self,
        auth: &Auth,
        key: Option<&Presented>,
        needs: impl IntoIterator<Item = (&'static str, &'a str)>,
    ) -> Result<(), Refusal> {
        if !self.on(auth) {
            return Ok(());
        }
        let key = key.ok_or(Refusal::Unauthenticated)?;
        if self.root.as_ref() == Some(key) {
            return Ok(());
        }
        let id = (auth.effect)
            .admits(key, OffsetDateTime::now_utc())
            .ok_or(Refusal::Unauthenticated)?;
        for (relation, object) in needs {
            if !auth.effect.allows(id, relation, object) {
                return Err(Refusal::Forbidden);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const RELATIONS: [&str; 4] = ["admin", "writer", "appender", "reader"];
    /// The relations that having `relation` gives, on the same object.
    fn implied(relation: &str) -> &'static [&'static str] {
        match relation {
            "admin" => &["admin", "writer", "appender", "reader"],
            "writer" => &["writer", "appender", "reader"],
            "appender" => &["appender"],
            _ => &["reader"],
        }
    }
    fn key(id: &str) -> AuthKey {
        AuthKey {
            attributes: BTreeMap::new(),
            disabled: false,
            expires: None,
            name: "key".into(),
            verifier: Presented::new(id).verifier().into(),
        }
    }

    proptest! {
        /// A key may do what its own grants give, on the object or on its Datashed.
        #[test]
        fn decisions_follow_the_model(
            granted in prop::collection::btree_set((0..2usize, 0..3usize, 0..4usize), 0..8),
        ) {
            let ids = ["00000000000000aa", "00000000000000bb"];
            let objects = [DATASHED, "flow:a", "flow:b"];
            let granted: Vec<_> = granted
                .into_iter()
                .map(|(id, object, relation)| (ids[id], objects[object], RELATIONS[relation]))
                .filter(|(_, object, relation)| *object == DATASHED || *relation != "admin")
                .collect();
            let writes = granted.iter().map(|(id, object, relation)| Grant {
                object: (*object).into(),
                relation: (*relation).into(),
                user: format!("key:{id}"),
            });
            let change = Change {
                keys: ids.map(|id| (id.to_owned(), Some(key(id)))).into(),
                deletes: vec![],
                writes: writes.collect(),
            };
            let auth = Auth::default();
            let auth = auth.advance(
                &[Intent::new(1, change.clone()).unwrap()],
                &[Intent::new(1, change).unwrap()],
                &1u8.into(),
            ).unwrap();
            let gate = Gate::default();
            for id in ids {
                for object in objects {
                    for relation in RELATIONS {
                        if object != DATASHED && relation == "admin" {
                            continue;
                        }
                        let allowed = granted.iter().any(|(user, on, has)| {
                            *user == id
                                && (*on == object || *on == DATASHED)
                                && implied(has).contains(&relation)
                        });
                        let decided = gate.decide(&auth, Some(&Presented::new(id)), [(relation, object)]);
                        let expected = if allowed { Ok(()) } else { Err(Refusal::Forbidden) };
                        prop_assert_eq!(decided, expected, "{} {} {}", id, relation, object);
                    }
                }
            }
            let stranger = Presented::new("other");
            prop_assert_eq!(gate.decide(&auth, Some(&stranger), []), Err(Refusal::Unauthenticated));
        }
    }

    /// Whatever breaks a rule changes nothing.
    #[test]
    fn invalid_changes_are_refused() -> Result<()> {
        let id = "00000000000000aa".to_owned();
        let grant = |object: &str, relation: &str, user: &str| Grant {
            object: object.into(),
            relation: relation.into(),
            user: user.into(),
        };
        let own = format!("key:{id}");
        let held = grant("flow:a", "writer", &own);
        let has = Change {
            keys: BTreeMap::from([(id.clone(), Some(key(&id)))]),
            deletes: vec![],
            writes: vec![held.clone()],
        };
        let directory = Directory::default().after(&has, &1u8.into())?;
        let keyed = |id: &str, key: Option<AuthKey>| Change {
            keys: BTreeMap::from([(id.into(), key)]),
            ..Default::default()
        };
        let written = |grant| Change {
            writes: vec![grant],
            ..Default::default()
        };
        let but = |edit: &dyn Fn(&mut AuthKey)| {
            let mut key = key(&id);
            edit(&mut key);
            keyed(&id, Some(key))
        };
        let refused = [
            Change::default(),
            written(held.clone()),
            written(grant("flow:a", "writer", "key:00000000000000bb")),
            written(grant("flow:a", "writer", "datashed:default")),
            written(grant("flow:a", "admin", &own)),
            written(grant("flow:a", "datashed", DATASHED)),
            written(grant("flow:A", "writer", &own)),
            written(grant("datashed:other", "writer", &own)),
            Change {
                deletes: vec![grant("flow:b", "writer", &own)],
                ..Default::default()
            },
            // Its grant would be left.
            keyed(&id, None),
            keyed("00000000000000bb", None),
            keyed("00000000000000bb", Some(key(&id))),
            keyed("bb", Some(key("bb"))),
            but(&|key| key.name = String::new()),
            but(&|key| key.name = "é".repeat(129)),
            but(&|key| key.expires = Some("tomorrow".into())),
            but(&|key| key.attributes = BTreeMap::from([("a".into(), "é".repeat(257))])),
            but(&|key| {
                key.attributes = (0..33).map(|n| (n.to_string(), String::new())).collect();
            }),
        ];
        for change in refused {
            assert!(directory.after(&change, &2u8.into()).is_err(), "{change:?}");
        }
        let longest = but(&|key| {
            key.name = "é".repeat(128);
            key.attributes = (0..32)
                .map(|n| (format!("{n:0>256}"), "é".repeat(256)))
                .collect();
        });
        let last = Change {
            keys: BTreeMap::from([(id.clone(), None)]),
            deletes: vec![held],
            writes: vec![],
        };
        for change in [longest, last] {
            directory.after(&change, &2u8.into())?;
        }
        Ok(())
    }
}
