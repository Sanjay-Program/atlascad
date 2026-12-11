//! Local credential store for real sign-in.
//!
//! Passwords are hashed with Argon2id and never stored or returned in clear. The store is a JSON
//! file beside the project (`<project>.users.json`), written atomically, so a restart keeps the
//! accounts and a crash cannot leave a half-written file that silently authenticates nobody.
//!
//! This is a local identity boundary, not an enterprise IdP: there is no SSO, no password reset by
//! email and no MFA. Those remain refused elsewhere rather than simulated here.

use argon2::Argon2;
use argon2::password_hash::rand_core::{OsRng, RngCore};
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Shortest password accepted. Long enough that the Argon2 cost is the limiting factor for an
/// online guess, and stated in the error so a client can show it.
pub const MIN_PASSWORD_CHARS: usize = 10;

/// Roles a self-service registration may choose. `Owner` and audit roles are deliberately absent:
/// a public form must not be able to grant them.
pub const SELF_SERVICE_ROLES: &[&str] = &["Design Engineer", "Viewer"];

/// One account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credential {
    pub user_id: String,
    pub email: String,
    pub name: String,
    pub role: String,
    /// PHC string (`$argon2id$v=19$...`). Never logged.
    pub password_hash: String,
    pub created_at: u64,
}

/// The accounts on this studio, keyed by lower-case email.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CredentialStore {
    #[serde(default)]
    users: BTreeMap<String, Credential>,
}

/// Why an account could not be created or verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredentialError {
    InvalidEmail,
    WeakPassword,
    RoleNotSelfService(String),
    Duplicate(String),
    Corrupt(String),
    Io(String),
}

impl std::fmt::Display for CredentialError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidEmail => f.write_str("email must contain an @ and a domain"),
            Self::WeakPassword => write!(
                f,
                "password must be at least {MIN_PASSWORD_CHARS} characters"
            ),
            Self::RoleNotSelfService(role) => write!(
                f,
                "role {role:?} cannot be granted by self-service; choose one of {SELF_SERVICE_ROLES:?}"
            ),
            Self::Duplicate(email) => write!(f, "an account for {email} already exists"),
            Self::Corrupt(why) => write!(f, "the credential file is not readable: {why}"),
            Self::Io(why) => write!(f, "credential file I/O: {why}"),
        }
    }
}

impl CredentialStore {
    /// Load the store, or an empty one when the file does not exist yet.
    ///
    /// A malformed file is an error, not an empty store: silently starting empty would let anyone
    /// re-register an existing address and take the account over.
    pub fn load(path: &Path) -> Result<Self, CredentialError> {
        match std::fs::read(path) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|e| CredentialError::Corrupt(e.to_string()))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(CredentialError::Io(error.to_string())),
        }
    }

    /// Write the store atomically: a temporary file in the same directory, then a rename.
    pub fn save(&self, path: &Path) -> Result<(), CredentialError> {
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|e| CredentialError::Io(format!("serialise: {e}")))?;
        let temporary = path.with_extension("users.json.tmp");
        std::fs::write(&temporary, bytes).map_err(|e| CredentialError::Io(e.to_string()))?;
        std::fs::rename(&temporary, path).map_err(|e| CredentialError::Io(e.to_string()))
    }

    pub fn len(&self) -> usize {
        self.users.len()
    }

    pub fn is_empty(&self) -> bool {
        self.users.is_empty()
    }

    /// Create an account. The password is hashed before it touches the map.
    pub fn register(
        &mut self,
        email: &str,
        password: &str,
        name: &str,
        role: &str,
        now: u64,
    ) -> Result<Credential, CredentialError> {
        let email = email.trim().to_ascii_lowercase();
        let (local, domain) = email.split_once('@').ok_or(CredentialError::InvalidEmail)?;
        if local.is_empty() || !domain.contains('.') || domain.starts_with('.') {
            return Err(CredentialError::InvalidEmail);
        }
        if password.chars().count() < MIN_PASSWORD_CHARS {
            return Err(CredentialError::WeakPassword);
        }
        if !SELF_SERVICE_ROLES.contains(&role) {
            return Err(CredentialError::RoleNotSelfService(role.to_string()));
        }
        if self.users.contains_key(&email) {
            return Err(CredentialError::Duplicate(email));
        }

        let salt = SaltString::generate(&mut OsRng);
        let password_hash = Argon2::default()
            .hash_password(password.as_bytes(), &salt)
            .map_err(|e| CredentialError::Corrupt(format!("hash: {e}")))?
            .to_string();
        let credential = Credential {
            user_id: format!("usr_{}", hex(&random_bytes::<8>())),
            email: email.clone(),
            name: if name.trim().is_empty() {
                local.to_string()
            } else {
                name.trim().to_string()
            },
            role: role.to_string(),
            password_hash,
            created_at: now,
        };
        self.users.insert(email, credential.clone());
        Ok(credential)
    }

    /// Verify an email/password pair. `None` for an unknown address and for a wrong password, so a
    /// caller cannot tell which one it was.
    pub fn verify(&self, email: &str, password: &str) -> Option<&Credential> {
        let credential = self.users.get(&email.trim().to_ascii_lowercase())?;
        let parsed = PasswordHash::new(&credential.password_hash).ok()?;
        Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .ok()
            .map(|()| credential)
    }

    /// The store's file for a project path.
    pub fn path_for(project: &Path) -> PathBuf {
        project.with_extension("users.json")
    }
}

/// A 256-bit session token, hex encoded. Unpredictable, unlike a timestamp-derived id.
pub fn session_token() -> String {
    format!("atlas_sess_{}", hex(&random_bytes::<32>()))
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    OsRng.fill_bytes(&mut bytes);
    bytes
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Can this role change the document? Read-only roles cannot, even with a valid session.
pub fn can_write(role: &str) -> bool {
    !matches!(role, "Viewer" | "Regulatory & ISO Reviewer")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> CredentialStore {
        CredentialStore::default()
    }

    #[test]
    fn a_password_is_hashed_and_verifies() -> Result<(), CredentialError> {
        let mut store = store();
        let credential = store.register(
            "Ada@Example.com",
            "correct horse battery",
            "Ada",
            "Design Engineer",
            1,
        )?;
        assert_eq!(credential.email, "ada@example.com");
        assert!(
            credential.password_hash.starts_with("$argon2id$"),
            "{}",
            credential.password_hash
        );
        assert!(!credential.password_hash.contains("correct horse"));
        assert!(
            store
                .verify("ada@example.com", "correct horse battery")
                .is_some()
        );
        assert!(
            store
                .verify("ADA@example.com", "correct horse battery")
                .is_some()
        );
        assert!(store.verify("ada@example.com", "wrong password").is_none());
        assert!(
            store
                .verify("nobody@example.com", "correct horse battery")
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn weak_inputs_and_privileged_roles_are_refused() {
        let mut store = store();
        assert_eq!(
            store.register("no-at-sign", "correct horse battery", "", "Viewer", 1),
            Err(CredentialError::InvalidEmail)
        );
        assert_eq!(
            store.register("a@b.com", "short", "", "Viewer", 1),
            Err(CredentialError::WeakPassword)
        );
        assert_eq!(
            store.register("a@b.com", "correct horse battery", "", "Owner", 1),
            Err(CredentialError::RoleNotSelfService("Owner".into()))
        );
        assert!(store.is_empty());
    }

    #[test]
    fn a_duplicate_address_is_refused() -> Result<(), CredentialError> {
        let mut store = store();
        store.register("a@b.com", "correct horse battery", "", "Viewer", 1)?;
        assert_eq!(
            store.register("A@B.com", "another long password", "", "Viewer", 2),
            Err(CredentialError::Duplicate("a@b.com".into()))
        );
        Ok(())
    }

    #[test]
    fn the_store_round_trips_through_a_file() -> Result<(), CredentialError> {
        let dir = std::env::temp_dir().join(format!("atlascad-cred-{}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|e| CredentialError::Io(e.to_string()))?;
        let path = dir.join("part.users.json");
        let mut store = store();
        store.register("a@b.com", "correct horse battery", "A", "Viewer", 1)?;
        store.save(&path)?;
        let loaded = CredentialStore::load(&path)?;
        assert_eq!(loaded.len(), 1);
        assert!(loaded.verify("a@b.com", "correct horse battery").is_some());
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn a_corrupt_file_is_an_error_not_an_empty_store() {
        let dir = std::env::temp_dir().join(format!("atlascad-cred-bad-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("part.users.json");
        let _ = std::fs::write(&path, b"{not json");
        assert!(matches!(
            CredentialStore::load(&path),
            Err(CredentialError::Corrupt(_))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tokens_are_unpredictable_and_hex() {
        let a = session_token();
        let b = session_token();
        assert_ne!(a, b);
        assert!(a.starts_with("atlas_sess_"));
        assert_eq!(a.len(), "atlas_sess_".len() + 64);
        assert!(
            a["atlas_sess_".len()..]
                .chars()
                .all(|c| c.is_ascii_hexdigit())
        );
    }

    #[test]
    fn only_read_only_roles_are_blocked_from_writing() {
        assert!(can_write("Design Engineer"));
        assert!(can_write("Owner"));
        assert!(!can_write("Viewer"));
        assert!(!can_write("Regulatory & ISO Reviewer"));
    }
}
