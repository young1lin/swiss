/*
 * Copyright 2026 young1lin
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *     https://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

//! The secret vault (SPEC §host.vault) — a namespace-isolated store for credential values that other
//! services reference as `${secret://name}` strings (SPEC §host.refs; whole-value bare refs
//! from the shipped SPEC §host.vault grammar are migrated to the envelope at load, refs.rs).
//!
//! Why it is NOT the env store: the env store doubles as the environment every child process
//! reads (envstore.rs merges its overlay into each spawn). A key saved for one http MCP has no
//! business being readable by every proc MCP, job script and local shell — so the vault keeps
//! its own file, its own lookup path, and no merge anywhere. Values only ever leave through
//! `refs::resolve` at a use point (SPEC §host.refs), and no API reads one back (SPEC §host.vault: write
//! only; a forgotten secret is re-stored, never revealed).
//!
//! The file is `secrets.json` — the same sealed envelope as every state file (statefile.rs),
//! device-bound through the DPAPI-protected master key (SPEC §core.masterkey). Copying it to another
//! machine, or another Windows user, yields ciphertext nobody can open, by design; `swiss
//! export` is the one sanctioned plaintext escape.
//!
//! Envelope shape: `{"rev": N, "secrets": {name -> value}}`. The rev is the discipline the
//! plugins API already has: every mutation bumps it and must name the rev it was planned
//! against, so two panels cannot silently overwrite each other. (SPEC §host.vault said "flat like the
//! env store"; the rev needs one counter, so the values are flat under one key — recorded as a
//! spec deviation in the commit that adds this file.)

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock};

use super::statefile::{left_in_place, read_secure_json, write_secure_json};
use crate::paths::data_path;

/// Where the sealed vault lives.
pub fn secret_store_path() -> PathBuf {
    data_path(&["secrets.json"])
}

/// Vault names are lowercase kebab — `[a-z][a-z0-9-]{0,63}` (SPEC §host.refs). Lowercase on
/// purpose: a different character class than `${UPPER_ENV}` refs, impossible to confuse by
/// eye or by grammar; kebab to match the plugin and page ids the panel already speaks.
pub fn valid_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 || !bytes[0].is_ascii_lowercase() {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// The in-process vault, loaded once at boot (same pattern as envstore's overlay). Values stay
/// resident because connect-time and run-time expansion needs them without re-reading the
/// sealed file; what is NOT resident is any copy in a child environment — nothing merges this
/// map into a spawn (SPEC §host.vault).
pub struct Vault {
    pub rev: u64,
    pub secrets: HashMap<String, String>,
    /// The one model's group list (SPEC §host.groups) - never empty; an old file reads as the
    /// single default group. Group labels are not values: they name a folder, not a
    /// credential, so they may appear in listings where a value never may.
    pub groups: Vec<String>,
    /// member name -> its group. Absent = unassigned = renders in the first group.
    pub member_groups: HashMap<String, String>,
    /// The manual row order (SPEC §host.vault): names in the order the panel shows them. Empty =
    /// name order; names no longer stored are tolerated until their own delete prunes
    /// them - the same leniency the member map has.
    pub order: Vec<String>,
}

static VAULT: OnceLock<RwLock<Vault>> = OnceLock::new();

fn vault() -> &'static RwLock<Vault> {
    VAULT.get_or_init(|| {
        RwLock::new(Vault {
            rev: 0,
            secrets: HashMap::new(),
            groups: vec!["default".to_string()],
            member_groups: HashMap::new(),
            order: Vec::new(),
        })
    })
}

fn empty_vault() -> Vault {
    Vault {
        rev: 0,
        secrets: HashMap::new(),
        groups: vec!["default".to_string()],
        member_groups: HashMap::new(),
        order: Vec::new(),
    }
}

/// Read the sealed file into a Vault. An absent file is an empty vault at rev 0 — first run. A
/// file that is there and cannot be read is an error and never reads as empty (SPEC §core.sealed).
fn read_file(path: &Path) -> Result<Vault, String> {
    let Some(raw) = read_secure_json(path)? else {
        return Ok(empty_vault());
    };
    if !raw.is_object() || raw.get("secrets").is_some_and(|s| !s.is_object()) {
        return Err(format!(
            "{}: expected a JSON object holding a secrets object",
            path.display()
        ));
    }
    let groups = raw
        .get("groups")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok(Vault {
        rev: raw.get("rev").and_then(|v| v.as_u64()).unwrap_or(0),
        secrets: raw
            .get("secrets")
            .and_then(|v| v.as_object())
            .map(|o| {
                o.iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect()
            })
            .unwrap_or_default(),
        // The one model's invariant (SPEC §host.groups): never an empty list. A file whose list
        // reads empty (hand-edited) materializes the default, so it stays recoverable.
        groups: if groups.is_empty() {
            vec!["default".to_string()]
        } else {
            groups
        },
        member_groups: raw
            .get("secretGroups")
            .and_then(|v| v.as_object())
            .map(|o| {
                o.iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect()
            })
            .unwrap_or_default(),
        // SPEC §host.vault: absent in every pre-26 file - name order, behavior unchanged.
        order: raw
            .get("order")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default(),
    })
}

/// The load-time step: fill the in-process vault. Called once at boot, next to
/// `inject_env_store`. A file that cannot be read boots an empty vault, so every reference to it
/// fails by name, and every mutation refuses until the file can be read (SPEC §core.sealed).
pub fn inject_vault(path: &Path) {
    let loaded = read_file(path).unwrap_or_else(|err| {
        crate::log::error(
            "the secret vault cannot be read; it stays as it is",
            Some(serde_json::json!({ "err": err })),
        );
        empty_vault()
    });
    if let Ok(mut v) = vault().write() {
        *v = loaded;
    }
}

/// The rev and the names on disk, for `swiss export`, which never carries a value.
pub fn stored_names(path: &Path) -> Result<(u64, Vec<String>), String> {
    let stored = read_file(path)?;
    Ok((stored.rev, stored.secrets.into_keys().collect()))
}

/// The one lookup a `secret://name` reference resolves against (refs.rs).
pub fn vault_lookup(name: &str) -> Option<String> {
    vault().read().ok()?.secrets.get(name).cloned()
}

/// Names, sorted — all a listing may ever see.
pub fn list_secrets() -> Vec<String> {
    match vault().read() {
        Ok(v) => {
            let mut names: Vec<String> = v.secrets.keys().cloned().collect();
            names.sort();
            names
        }
        Err(_) => Vec::new(),
    }
}

/// The revision every mutation must name (SPEC §host.vault).
pub fn vault_rev() -> u64 {
    vault().read().map(|v| v.rev).unwrap_or(0)
}

/// Is this name stored? The family's member check (SPEC §host.groups) - presence, never the value.
pub fn vault_has(name: &str) -> bool {
    vault()
        .read()
        .map(|v| v.secrets.contains_key(name))
        .unwrap_or(false)
}

/// The group list (SPEC §host.groups) - names only, never a value. Never empty.
pub fn vault_groups() -> Vec<String> {
    vault()
        .read()
        .map(|v| {
            if v.groups.is_empty() {
                vec!["default".to_string()]
            } else {
                v.groups.clone()
            }
        })
        .unwrap_or_else(|_| vec!["default".to_string()])
}

/// The group one secret renders under (SPEC §host.groups): its stored assignment while that group
/// still exists, else the first group - the sink rule every scope shares. Works for names
/// that are not stored: a listing asks before it filters.
pub fn vault_group_of(name: &str) -> String {
    let v = vault().read();
    let Ok(v) = v else {
        return "default".to_string();
    };
    let first = v
        .groups
        .first()
        .cloned()
        .unwrap_or_else(|| "default".to_string());
    v.member_groups
        .get(name)
        .filter(|g| v.groups.iter().any(|n| n == *g))
        .cloned()
        .unwrap_or(first)
}

/// The stored row order (SPEC §host.vault), raw: names no longer stored may ride along until their
/// own delete prunes them - readers rank unknown names last anyway.
pub fn vault_order() -> Vec<String> {
    vault().read().map(|v| v.order.clone()).unwrap_or_default()
}

/// The stored values an output mask hides - for a mask only, never for display (no API reads
/// a value back). Values shorter than 8 bytes stay out, the floor every output mask shares: a
/// short value is a common word, and masking it would garble text without hiding anything.
/// Longest first, so a value that contains another is masked whole.
pub fn mask_values() -> Vec<String> {
    let mut values: Vec<String> = vault()
        .read()
        .map(|v| v.secrets.values().filter(|s| s.len() >= 8).cloned().collect())
        .unwrap_or_default();
    values.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    values.dedup();
    values
}

/// Byte offsets of the first stored value of 8 bytes or more inside `text`. The value
/// itself is not returned.
pub fn stored_span(text: &str) -> Option<(usize, usize)> {
    for value in mask_values() {
        if let Some(start) = text.find(value.as_str()) {
            return Some((start, start + value.len()));
        }
    }
    None
}

/// `text` with every stored value masked (SPEC §host.vault): the last guard on what goes back
/// to a model, whatever put the value there - a file a command wrote, a config read back, an
/// error echoing a header. A mask, not a seal: a value a command re-encodes passes it.
pub fn mask_stored(text: &str) -> String {
    let mut out = text.to_string();
    for value in mask_values() {
        if out.contains(value.as_str()) {
            out = out.replace(value.as_str(), super::literal::MASK);
        }
    }
    out
}

/// One entry of an agent's secret grant (SPEC §llm.agents): `*` for every stored secret,
/// `group:<group>` for a vault group's members, or one secret's name.
pub fn valid_grant(item: &str) -> bool {
    item == "*"
        || item
            .strip_prefix("group:")
            .is_some_and(|g| !g.trim().is_empty() && g.len() <= 64 && !g.chars().any(char::is_control))
        || valid_name(item)
}

/// Does a grant cover the secret `name`? A group entry reads the name's group now, so moving
/// a secret between groups moves its grant with it.
pub fn grant_covers(grant: &[String], name: &str) -> bool {
    grant.iter().any(|item| {
        item == "*" || item == name || item.strip_prefix("group:").is_some_and(|g| g == vault_group_of(name))
    })
}

/// The stored secrets a grant covers, in name order, each with its group: what an agent is
/// told it may use - names only, never a value.
pub fn granted(grant: &[String]) -> Vec<(String, String)> {
    if grant.is_empty() {
        return Vec::new();
    }
    list_secrets()
        .into_iter()
        .filter(|name| grant_covers(grant, name))
        .map(|name| {
            let group = vault_group_of(&name);
            (name, group)
        })
        .collect()
}

/// Replace the whole group model in ONE rev-checked write (SPEC §host.groups, SPEC §host.vault): the
/// family's five verbs all reduce to a new list, a new member map and a row order, computed
/// by the caller against the one model, and land here as a single mutation - the same
/// discipline a value write has. The map's keys are NOT validated against stored names:
/// callers keep it honest, and a stale entry is harmless (it renders nothing and the next
/// delete drops it). The order gets the same leniency.
pub fn set_vault_groups(
    path: &Path,
    expect_rev: u64,
    groups: Vec<String>,
    member_groups: HashMap<String, String>,
    order: Vec<String>,
) -> Result<u64, MutateError> {
    if groups.is_empty() {
        return Err(MutateError::InvalidName(
            "at least one group must remain".to_string(),
        ));
    }
    let _one = one_mutation();
    let current = vault().read().map(|v| (v.rev, v.secrets.clone())).ok();
    let Some((rev, secrets)) = current else {
        return Err(MutateError::Seal("vault lock poisoned".into()));
    };
    if rev != expect_rev {
        return Err(MutateError::RevMismatch {
            have: rev,
            saw: expect_rev,
        });
    }
    persist_then_commit(
        path,
        Vault {
            rev: rev + 1,
            secrets,
            groups,
            member_groups,
            order,
        },
    )
}

/// What a mutation can fail with; the API layer maps these to 400 / 404 / 409 / 500.
#[derive(Debug)]
pub enum MutateError {
    /// The name is not lowercase kebab — the message explains the grammar.
    InvalidName(String),
    /// Someone else mutated the vault after the caller read its rev.
    RevMismatch { have: u64, saw: u64 },
    /// DELETE of a name that is not stored.
    NotFound,
    /// The sealed write failed; nothing changed in memory (persist-then-commit).
    Seal(String),
}

impl MutateError {
    pub fn message(&self) -> String {
        match self {
            MutateError::InvalidName(name) => format!(
                "invalid secret name '{name}': secret names are lowercase kebab ([a-z][a-z0-9-]{{0,63}})"
            ),
            MutateError::RevMismatch { have, saw } => format!(
                "the vault changed since rev {saw} (now at {have}) — reload and retry"
            ),
            MutateError::NotFound => "no such secret".into(),
            MutateError::Seal(e) => format!("could not seal the vault: {e}"),
        }
    }
}

static MUTATION: Mutex<()> = Mutex::new(());

/// HOST.VAULT (SPEC §host.vault). The composition installs the bus publish; a test installs
/// a counter. The hook must not mutate the vault: it runs while the mutation lock is held.
static VAULT_NOTICE: Mutex<Option<Arc<dyn Fn() + Send + Sync>>> = Mutex::new(None);

/// Where a vault notice goes. `None` is the boot default and every process that does not
/// own the bus, so a CLI import in another process publishes nothing.
pub fn set_vault_notice(hook: Option<Arc<dyn Fn() + Send + Sync>>) {
    *VAULT_NOTICE.lock().unwrap_or_else(PoisonError::into_inner) = hook;
}

fn vault_changed() {
    let hook = VAULT_NOTICE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if let Some(hook) = hook {
        hook();
    }
}

/// One mutation at a time: the rev compare, the sealed write and the commit are one step, or two
/// writers on one rev both pass the compare and the second silently drops the first (SPEC
/// §host.vault). A poisoned lock still serves: persist-then-commit leaves no half-done state behind.
fn one_mutation() -> MutexGuard<'static, ()> {
    MUTATION.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The file's shape for one vault.
fn file_value(vault: &Vault) -> serde_json::Value {
    serde_json::json!({
        "rev": vault.rev,
        "secrets": vault.secrets,
        "groups": vault.groups,
        "secretGroups": vault.member_groups,
        "order": vault.order,
    })
}

/// Persist a candidate vault, then commit it to the static on success — a failed seal leaves
/// the in-process vault exactly as it was, so a later PUT built on the old rev still matches.
/// A file that cannot be read refuses the write: an empty vault at boot must not become the file
/// on the first edit (SPEC §core.sealed).
fn persist_then_commit(path: &Path, candidate: Vault) -> Result<u64, MutateError> {
    read_file(path).map_err(|err| MutateError::Seal(left_in_place(err)))?;
    write_secure_json(path, &file_value(&candidate)).map_err(MutateError::Seal)?;
    let rev = candidate.rev;
    let committed = if let Ok(mut v) = vault().write() {
        *v = candidate;
        true
    } else {
        false
    };
    // GET reads the in-process vault. Publish only after that copy moved.
    if committed {
        vault_changed();
    }
    Ok(rev)
}

/// Store or overwrite one secret (SPEC §host.vault). `expect_rev` is the rev the caller saw.
pub fn put_secret(
    path: &Path,
    name: &str,
    value: &str,
    expect_rev: u64,
) -> Result<u64, MutateError> {
    if !valid_name(name) {
        return Err(MutateError::InvalidName(name.to_string()));
    }
    let _one = one_mutation();
    // A value write must not touch the group model (SPEC §host.groups) or the row order
    // (SPEC §host.vault): the groups, the member map and the order ride along untouched - a new
    // name carries no assignment, renders in the first group and ranks after every
    // mentioned name.
    let current = vault()
        .read()
        .map(|v| {
            (
                v.rev,
                v.secrets.clone(),
                v.groups.clone(),
                v.member_groups.clone(),
                v.order.clone(),
            )
        })
        .ok();
    let Some((rev, mut secrets, groups, member_groups, order)) = current else {
        return Err(MutateError::Seal("vault lock poisoned".into()));
    };
    if rev != expect_rev {
        return Err(MutateError::RevMismatch {
            have: rev,
            saw: expect_rev,
        });
    }
    secrets.insert(name.to_string(), value.to_string());
    persist_then_commit(
        path,
        Vault {
            rev: rev + 1,
            secrets,
            groups,
            member_groups,
            order,
        },
    )
}

/// Bulk restore for 'swiss import' (SPEC §host.vault): what the file becomes once imported entries
/// merge into it, imported values winning over what is stored — the same semantics the env
/// section of a bundle has. Nothing is deleted: a name absent from the bundle keeps its value,
/// because an import is a restore, not a mirror. Entries whose name is not valid or whose value
/// is not a string are skipped, not fatal — the env section of a bundle tolerates the same, and
/// one bad hand-edited entry must not cost the operator the other forty. [import_with] hands
/// the result to the caller's batch, so it lands together with the rest of the bundle. A file
/// that cannot be read is an error.
pub fn merged_for_import(
    path: &Path,
    entries: &serde_json::Map<String, serde_json::Value>,
) -> Result<serde_json::Value, String> {
    merged_vault(path, entries).map(|merged| file_value(&merged))
}

fn merged_vault(
    path: &Path,
    entries: &serde_json::Map<String, serde_json::Value>,
) -> Result<Vault, String> {
    // Merge against the FILE, not the in-process vault: 'swiss import' runs in a fresh CLI
    // process where nothing has injected the vault yet, and the merge promise (a name the
    // bundle does not mention keeps its value) is about what is stored on disk.
    // The bundle restores VALUES; the group model on disk rides along untouched - the
    // same keep-what-is-there promise a name the bundle does not mention already has.
    let mut merged = read_file(path).map_err(left_in_place)?;
    merged.rev += 1;
    for (name, value) in entries {
        if !valid_name(name) {
            continue;
        }
        if let Some(s) = value.as_str() {
            merged.secrets.insert(name.clone(), s.to_string());
        }
    }
    Ok(merged)
}

/// Whether an import would store a value. Masked, empty and illegal names are not values
/// (SPEC §host.vault): they must not rewrite the file or publish a notice.
pub fn import_would_store(entries: &serde_json::Map<String, serde_json::Value>) -> bool {
    entries
        .iter()
        .any(|(name, value)| valid_name(name) && value.as_str().is_some())
}

/// Restore `entries` into the vault as one part of a bundle (SPEC §host.cli, §host.vault).
/// The merged file goes to `write` beside the bundle's other files, so they all land or none
/// do; only after `write` succeeded does the in-process copy take the merge and HOST.VAULT
/// publish. `write` gets `None` when nothing would be stored (masked, empty or illegal
/// names): the vault is not rewritten and nothing publishes. A vault that cannot be read
/// refuses before `write` runs, so the other files stay untouched too. Returns whether a
/// value was stored.
pub fn import_with(
    path: &Path,
    entries: &serde_json::Map<String, serde_json::Value>,
    write: impl FnOnce(Option<(PathBuf, serde_json::Value)>) -> Result<(), String>,
) -> Result<bool, String> {
    let _one = one_mutation();
    if !import_would_store(entries) {
        if !entries.is_empty() {
            read_file(path).map_err(left_in_place)?;
        }
        write(None)?;
        return Ok(false);
    }
    let merged = merged_vault(path, entries)?;
    write(Some((path.to_path_buf(), file_value(&merged))))?;
    let committed = if let Ok(mut slot) = vault().write() {
        *slot = merged;
        true
    } else {
        false
    };
    if committed {
        vault_changed();
    }
    Ok(true)
}

/// Remove one secret. Absent names answer NotFound rather than quietly bumping the rev.
pub fn delete_secret(path: &Path, name: &str, expect_rev: u64) -> Result<u64, MutateError> {
    let _one = one_mutation();
    let current = vault().read().map(|v| (v.rev, v.secrets.clone())).ok();
    let Some((rev, mut secrets)) = current else {
        return Err(MutateError::Seal("vault lock poisoned".into()));
    };
    if rev != expect_rev {
        return Err(MutateError::RevMismatch {
            have: rev,
            saw: expect_rev,
        });
    }
    if secrets.remove(name).is_none() {
        return Err(MutateError::NotFound);
    }
    // The assignment must not outlive its name (SPEC §host.groups): a ghost member would ride
    // along into the next family mutation's set_names answer.
    let member_groups = vault()
        .read()
        .map(|v| {
            let mut m = v.member_groups.clone();
            m.remove(name);
            m
        })
        .unwrap_or_default();
    let groups = vault()
        .read()
        .map(|v| {
            if v.groups.is_empty() {
                vec!["default".to_string()]
            } else {
                v.groups.clone()
            }
        })
        .unwrap_or_else(|_| vec!["default".to_string()]);
    // The row order must not outlive the name either (SPEC §host.vault): a stale slot ranks
    // nowhere, but the next set_order would have to carry it forever.
    let order = vault()
        .read()
        .map(|v| v.order.iter().filter(|n| *n != name).cloned().collect())
        .unwrap_or_default();
    persist_then_commit(
        path,
        Vault {
            rev: rev + 1,
            secrets,
            groups,
            member_groups,
            order,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name_ok(n: &str) {
        assert!(valid_name(n), "{n} should be a valid name");
    }
    fn name_bad(n: &str) {
        assert!(!valid_name(n), "{n} should be rejected");
    }

    #[test]
    fn names_are_lowercase_kebab() {
        name_ok("a");
        name_ok("stripe-key");
        name_ok("context7");
        name_ok("a-b-c-123");
        // The grammar is [a-z][a-z0-9-]{0,63} verbatim (SPEC §host.refs): a trailing dash is
        // ugly but legal, and inventing extra rules is not this function's job.
        name_ok("trailing-dash-");
        name_bad("");
        name_bad("A");
        name_bad("Upper-Kebab");
        name_bad("under_score");
        name_bad("1starts-with-digit");
        name_bad("-leading-dash");
        name_bad(&"x".repeat(65));
    }

    // SPEC §core.sealed: the vault boots empty on a file it cannot read, and the first edit used to
    // make that empty vault the file. Every value it held was gone even if the key came back.
    #[test]
    fn a_vault_file_that_cannot_be_read_is_never_written_over() {
        let _guard = crate::paths::DATA_DIR_LOCK.blocking_lock();
        let home = crate::paths::test_home();
        crate::secure::key::use_test_master_key();
        let path = home.join("secrets-torn.json");

        for (planted, shape) in [
            ("{ not json", "torn"),
            ("[1, 2]", "not an object"),
            (r#"{"secrets": "nope"}"#, "secrets is not an object"),
        ] {
            std::fs::write(&path, planted).expect("plant the file");
            inject_vault(&path);
            let rev = vault_rev();
            assert!(
                matches!(
                    put_secret(&path, "torn-vault-value", "v", rev),
                    Err(MutateError::Seal(_))
                ),
                "{shape}"
            );
            assert!(merged_for_import(&path, &serde_json::Map::new()).is_err(), "{shape}");
            assert!(stored_names(&path).is_err(), "{shape}");
            assert_eq!(vault_lookup("torn-vault-value"), None, "{shape}");
        }
        std::fs::write(&path, "{ not json").expect("plant again");
        let _ = put_secret(&path, "torn-vault-value", "v", vault_rev());
        assert_eq!(std::fs::read_to_string(&path).expect("kept"), "{ not json");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn put_then_lookup_then_delete_round_trips() {
        let _guard = crate::paths::DATA_DIR_LOCK.blocking_lock();
        // Pin the test key before the shared vault file: one sealed under the OS key by
        // whichever test ran first cannot be read once another test pins this one.
        crate::secure::key::use_test_master_key();
        let home = crate::paths::test_home();
        let path = home.join("secrets.json");
        inject_vault(&path);

        let rev0 = vault_rev();
        let rev1 = put_secret(&path, "stripe-key", "sk_live_abcd", rev0).expect("first put");
        assert_eq!(rev1, rev0 + 1);
        assert_eq!(vault_lookup("stripe-key").as_deref(), Some("sk_live_abcd"));
        // Containment, not equality: one in-process vault serves the whole test binary, and
        // other tests plant their own uniquely-named secrets into it.
        assert!(list_secrets().contains(&"stripe-key".to_string()));

        // The sealed file must not carry the plaintext.
        let raw = std::fs::read(&path).expect("the vault file exists");
        let raw_text = String::from_utf8_lossy(&raw);
        assert!(
            !raw_text.contains("sk_live_abcd"),
            "the value never lands in the clear"
        );

        // Wrong rev answers a mismatch carrying both numbers.
        match put_secret(&path, "other", "v", rev0) {
            Err(MutateError::RevMismatch { have, saw }) => {
                assert_eq!((have, saw), (rev1, rev0));
            }
            other => panic!("expected a rev mismatch, got {other:?}"),
        }

        let rev2 = delete_secret(&path, "stripe-key", rev1).expect("delete");
        assert_eq!(vault_lookup("stripe-key"), None);
        assert!(!list_secrets().contains(&"stripe-key".to_string()));
        match delete_secret(&path, "stripe-key", rev2) {
            Err(MutateError::NotFound) => {}
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    // SPEC §host.vault: the rev is a compare-and-swap. Writers on one rev used to each pass the
    // compare and then overwrite one another, so a write answered 200 and was gone.
    #[test]
    fn of_several_writers_on_one_rev_exactly_one_lands() {
        let _guard = crate::paths::DATA_DIR_LOCK.blocking_lock();
        crate::secure::key::use_test_master_key();
        let path = crate::paths::test_home().join("secrets.json");
        inject_vault(&path);
        let rev = vault_rev();
        let names: Vec<String> = (0..8).map(|n| format!("race-{n}")).collect();

        let start = std::sync::Barrier::new(names.len());
        let answers: Vec<(String, Result<u64, MutateError>)> = std::thread::scope(|scope| {
            let writers: Vec<_> = names
                .iter()
                .map(|name| {
                    let (path, start) = (&path, &start);
                    scope.spawn(move || {
                        start.wait();
                        (name.clone(), put_secret(path, name, "v", rev))
                    })
                })
                .collect();
            writers.into_iter().map(|w| w.join().expect("a writer")).collect()
        });

        let landed: Vec<&String> = answers.iter().filter(|(_, a)| a.is_ok()).map(|(n, _)| n).collect();
        assert_eq!(landed.len(), 1, "{answers:?}");
        assert_eq!(vault_rev(), rev + 1);
        for (name, answer) in &answers {
            assert_eq!(vault_has(name), answer.is_ok(), "{answers:?}");
            assert!(matches!(answer, Ok(_) | Err(MutateError::RevMismatch { .. })), "{answers:?}");
        }
        let _ = delete_secret(&path, landed[0], vault_rev());
    }

    #[test]
    fn an_invalid_name_never_mutates_anything() {
        let _guard = crate::paths::DATA_DIR_LOCK.blocking_lock();
        crate::secure::key::use_test_master_key();
        let home = crate::paths::test_home();
        let path = home.join("secrets.json");
        inject_vault(&path);
        let rev0 = vault_rev();
        match put_secret(&path, "BadName", "v", rev0) {
            Err(e @ MutateError::InvalidName(_)) => {
                let msg = e.message();
                assert!(
                    msg.contains("lowercase kebab"),
                    "explains the grammar: {msg}"
                );
            }
            other => panic!("expected InvalidName, got {other:?}"),
        }
        // Nothing changed — not the rev, not the vault.
        assert_eq!(vault_rev(), rev0, "a rejected name does not bump the rev");
        assert_eq!(vault_lookup("BadName"), None);
    }

    #[test]
    fn inject_loads_a_pre_sealed_vault() {
        let _guard = crate::paths::DATA_DIR_LOCK.blocking_lock();
        crate::secure::key::use_test_master_key();
        let home = crate::paths::test_home();
        let path = home.join("secrets.json");
        inject_vault(&path);
        let rev = put_secret(&path, "reload-me", "v1", vault_rev()).expect("put");
        // A fresh process would call inject_vault on the existing file.
        inject_vault(&path);
        assert_eq!(vault_rev(), rev);
        assert_eq!(vault_lookup("reload-me").as_deref(), Some("v1"));
        let _ = delete_secret(&path, "reload-me", vault_rev());
    }
    #[test]
    fn vault_order_round_trips_and_a_delete_prunes_it() {
        // SPEC §host.vault: the order is the model's third list. Empty means name order (every
        // pre-26 file), a write lands it beside the groups, a reload keeps it, a value
        // write carries it along, and a delete prunes its own slot - a name that was never
        // stored is tolerated until then.
        let _guard = crate::paths::DATA_DIR_LOCK.blocking_lock();
        crate::secure::key::use_test_master_key();
        let home = crate::paths::test_home();
        let path = home.join("secrets.json");
        inject_vault(&path);
        assert!(vault_order().is_empty(), "an old file reads as name order");

        let rev0 = vault_rev();
        put_secret(&path, "ord-a", "v", rev0).expect("put");
        put_secret(&path, "ord-b", "v", vault_rev()).expect("put");
        set_vault_groups(
            &path,
            vault_rev(),
            vault_groups(),
            std::collections::HashMap::new(),
            vec!["ord-b".to_string(), "ghost".to_string()],
        )
        .expect("order write");
        assert_eq!(
            vault_order(),
            vec!["ord-b".to_string(), "ghost".to_string()]
        );

        inject_vault(&path);
        assert_eq!(
            vault_order(),
            vec!["ord-b".to_string(), "ghost".to_string()],
            "the order persists like the groups"
        );

        put_secret(&path, "ord-c", "v", vault_rev()).expect("put");
        assert_eq!(
            vault_order(),
            vec!["ord-b".to_string(), "ghost".to_string()]
        );

        let _ = delete_secret(&path, "ord-b", vault_rev());
        assert_eq!(
            vault_order(),
            vec!["ghost".to_string()],
            "only its own slot goes"
        );
        let _ = delete_secret(&path, "ord-c", vault_rev());
        let _ = delete_secret(&path, "ord-a", vault_rev());
    }

    #[test]
    fn the_mask_hides_every_stored_value_of_eight_bytes_or_more() {
        let _guard = crate::paths::DATA_DIR_LOCK.blocking_lock();
        crate::secure::key::use_test_master_key();
        let path = crate::paths::test_home().join("secrets.json");
        inject_vault(&path);
        put_secret(&path, "mask-long", "long-value-1234", vault_rev()).expect("put");
        put_secret(&path, "mask-longer", "long-value-12345678", vault_rev()).expect("put");
        put_secret(&path, "mask-short", "short", vault_rev()).expect("put");
        let masked = mask_stored("a long-value-12345678 b long-value-1234 c short");
        assert_eq!(masked, format!("a {m} b {m} c short", m = super::super::literal::MASK));
        assert!(mask_values().iter().all(|v| v.len() >= 8));
        for name in ["mask-long", "mask-longer", "mask-short"] {
            let _ = delete_secret(&path, name, vault_rev());
        }
    }

    #[test]
    fn a_grant_covers_names_groups_or_everything() {
        let _guard = crate::paths::DATA_DIR_LOCK.blocking_lock();
        crate::secure::key::use_test_master_key();
        let path = crate::paths::test_home().join("secrets.json");
        inject_vault(&path);
        put_secret(&path, "grant-a", "v", vault_rev()).expect("put");
        put_secret(&path, "grant-b", "v", vault_rev()).expect("put");
        let mut members = std::collections::HashMap::new();
        members.insert("grant-b".to_string(), "Deploy".to_string());
        set_vault_groups(&path, vault_rev(), vec!["default".into(), "Deploy".into()], members, vec![]).expect("regroup");

        assert!(grant_covers(&["grant-a".into()], "grant-a"));
        assert!(!grant_covers(&["grant-a".into()], "grant-b"));
        assert!(grant_covers(&["group:Deploy".into()], "grant-b"));
        assert!(!grant_covers(&["group:Deploy".into()], "grant-a"));
        assert!(grant_covers(&["*".into()], "grant-a"));
        assert!(!grant_covers(&[], "grant-a"), "no grant covers nothing");
        let listed = granted(&["group:Deploy".into(), "grant-a".into()]);
        assert!(listed.contains(&("grant-a".into(), "default".into())), "{listed:?}");
        assert!(listed.contains(&("grant-b".into(), "Deploy".into())), "{listed:?}");
        assert!(granted(&[]).is_empty());
        for ok in ["*", "group:Deploy", "group:My keys", "grant-a"] {
            assert!(valid_grant(ok), "{ok}");
        }
        for bad in ["", "group:", "group: ", "Grant-A", "**", "under_score"] {
            assert!(!valid_grant(bad), "{bad}");
        }

        set_vault_groups(&path, vault_rev(), vec!["default".into()], std::collections::HashMap::new(), vec![]).expect("restore");
        for name in ["grant-a", "grant-b"] {
            let _ = delete_secret(&path, name, vault_rev());
        }
    }

    #[test]
    fn vault_groups_default_and_round_trip() {
        // SPEC §host.groups: the vault carries the one model - a group list plus a member map -
        // beside the values. An old file names neither, so it reads as the single default
        // group with every secret unassigned (they render in the first group).
        let _guard = crate::paths::DATA_DIR_LOCK.blocking_lock();
        crate::secure::key::use_test_master_key();
        let home = crate::paths::test_home();
        let path = home.join("secrets.json");
        inject_vault(&path);
        assert_eq!(vault_groups(), vec!["default".to_string()]);

        // One write moves a secret and renames the list - the rev advances once, exactly
        // like a value write (SPEC §host.groups: a regroup is one mutation).
        let rev0 = vault_rev();
        put_secret(&path, "g6-key", "v", rev0).expect("put");
        let rev1 = vault_rev();
        let mut members = std::collections::HashMap::new();
        members.insert("g6-key".to_string(), "Ops".to_string());
        let rev2 = set_vault_groups(
            &path,
            rev1,
            vec!["default".to_string(), "Ops".to_string()],
            members,
            vec![], // this write predates any manual order (SPEC §host.vault)
        )
        .expect("regroup");
        assert_eq!(rev2, rev1 + 1, "a regroup is one rev bump");
        assert_eq!(
            vault_groups(),
            vec!["default".to_string(), "Ops".to_string()]
        );
        assert_eq!(vault_group_of("g6-key"), "Ops");
        // An unassigned or unknown name answers the first group - the sink rule.
        assert_eq!(vault_group_of("never-stored"), "default");

        // A reload from the sealed file keeps the assignment: groups persist like values.
        inject_vault(&path);
        assert_eq!(vault_group_of("g6-key"), "Ops");

        // Deleting the secret drops its assignment - no ghost member in a later set_names.
        let _ = delete_secret(&path, "g6-key", vault_rev());
        assert_eq!(
            vault_group_of("g6-key"),
            "default",
            "no assignment outlives the name"
        );

        // The sealed file carries the group labels but never the value.
        let raw = String::from_utf8_lossy(&std::fs::read(&path).expect("file")).to_string();
        assert!(!raw.contains("\"v\""), "the value never lands in the clear");
    }

    use std::sync::{Arc, Mutex};

    struct SilenceNotice;
    impl Drop for SilenceNotice {
        fn drop(&mut self) {
            set_vault_notice(None);
        }
    }

    fn count_notices() -> (SilenceNotice, Arc<Mutex<u32>>) {
        let hits = Arc::new(Mutex::new(0u32));
        let sink = hits.clone();
        set_vault_notice(Some(Arc::new(move || {
            *sink.lock().expect("hits") += 1;
        })));
        (SilenceNotice, hits)
    }

    // SPEC §host.vault: put, delete and a group write each publish once; a refused write publishes nothing.
    #[test]
    fn put_delete_and_groups_each_publish_once_and_a_refusal_publishes_nothing() {
        let _guard = crate::paths::DATA_DIR_LOCK.blocking_lock();
        crate::secure::key::use_test_master_key();
        let path = crate::paths::test_home().join("secrets-notice.json");
        let _ = std::fs::remove_file(&path);
        inject_vault(&path);
        let (_silence, hits) = count_notices();
        let rev = put_secret(&path, "notice-key", "v", vault_rev()).expect("put");
        assert_eq!(*hits.lock().expect("hits"), 1);
        assert!(put_secret(&path, "NotAName", "v", rev).is_err());
        assert!(put_secret(&path, "notice-key", "v", 0).is_err());
        assert_eq!(*hits.lock().expect("hits"), 1, "a refused put publishes nothing");
        let rev = delete_secret(&path, "notice-key", rev).expect("delete");
        assert_eq!(*hits.lock().expect("hits"), 2);
        assert!(delete_secret(&path, "notice-key", rev).is_err());
        assert_eq!(*hits.lock().expect("hits"), 2, "a missing name publishes nothing");
        let _ = set_vault_groups(
            &path,
            vault_rev(),
            vec!["default".into(), "ops".into()],
            std::collections::HashMap::new(),
            Vec::new(),
        )
        .expect("groups");
        assert_eq!(*hits.lock().expect("hits"), 3);
        assert!(set_vault_groups(
            &path,
            0,
            Vec::new(),
            std::collections::HashMap::new(),
            Vec::new(),
        )
        .is_err());
        assert_eq!(*hits.lock().expect("hits"), 3, "a refused group write publishes nothing");
        let _ = std::fs::remove_file(&path);
    }

    // SPEC §host.vault: an import that stores a value publishes once, after GET can see it; a no-op publishes nothing.
    #[test]
    fn an_import_merge_publishes_once_and_a_noop_publishes_nothing() {
        let _guard = crate::paths::DATA_DIR_LOCK.blocking_lock();
        crate::secure::key::use_test_master_key();
        let path = crate::paths::test_home().join("secrets-import-notice.json");
        let _ = std::fs::remove_file(&path);
        inject_vault(&path);
        let (_silence, hits) = count_notices();

        // What the bundle's batch does with the vault file it is handed.
        let land = |file: Option<(PathBuf, serde_json::Value)>| match file {
            Some((at, value)) => write_secure_json(&at, &value),
            None => Ok(()),
        };
        let mut empty = serde_json::Map::new();
        assert!(!import_with(&path, &empty, land).expect("empty"));
        assert_eq!(*hits.lock().expect("hits"), 0);
        assert!(!path.exists(), "a no-op import does not create the file");

        empty.insert("NotAName".into(), serde_json::json!("x"));
        assert!(!import_with(&path, &empty, land).expect("illegal"));
        assert_eq!(*hits.lock().expect("hits"), 0);

        // A batch that fails leaves the vault where it was: no value in GET, no notice.
        let mut entries = serde_json::Map::new();
        entries.insert("imported-key".into(), serde_json::json!("sk_live"));
        let err = import_with(&path, &entries, |_| Err("a sibling file refused".into()));
        assert_eq!(err, Err("a sibling file refused".to_string()));
        assert_eq!(*hits.lock().expect("hits"), 0);
        assert_eq!(vault_lookup("imported-key"), None);
        assert!(!path.exists(), "the refused batch wrote no vault");

        assert!(import_with(&path, &entries, land).expect("merge"));
        assert_eq!(*hits.lock().expect("hits"), 1);
        assert_eq!(vault_lookup("imported-key").as_deref(), Some("sk_live"));
        assert!(list_secrets().contains(&"imported-key".to_string()));
        assert_eq!(stored_names(&path).expect("stored").1, vec!["imported-key".to_string()]);
        let _ = std::fs::remove_file(&path);
    }
}
