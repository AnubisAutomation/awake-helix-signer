//! The remembered key: what is written (an encrypted keystore only, mode 0600),
//! how it is unlocked on desktop (password) and on phones (a fake of the
//! biometric seal), and what invalidation, cancelling and forgetting do.

use std::sync::{Arc, Mutex};

use helix_signer_app_lib::backend::{KeyInput, Secret};
use helix_signer_app_lib::vault::{self, BiometricError, Biometrics, Method, Prompt, Vault, FILE_NAME};
use helix_signer_app_lib::views::CommandError;
use zeroize::Zeroizing;

const ADDRESS: &str = "0x814CEceE4ab7a2c37ED2F2C67bef5B325Ac53bDF";

fn prompt() -> Prompt {
    Prompt { title: "Unlock".into(), subtitle: String::new(), cancel: "Cancel".into() }
}

/// The keystore "export" of the loaded key: records the password it was asked to use.
fn exporter(used: &Mutex<Vec<String>>) -> impl Fn(&str) -> Result<String, CommandError> + '_ {
    move |password: &str| {
        used.lock().unwrap().push(password.to_string());
        Ok(format!("{{\"crypto\":\"sealed with {} chars\"}}", password.len()))
    }
}

fn secret(text: &str) -> Secret {
    Secret(Zeroizing::new(text.to_string()))
}

fn keystore_of(input: &KeyInput) -> (String, String) {
    match input {
        KeyInput::Keystore { path: None, json: Some(json), password } => (json.clone(), password.0.to_string()),
        other => panic!("not a keystore input: {other:?}"),
    }
}

#[derive(Default)]
struct FakeBiometrics {
    available: bool,
    sealed: Mutex<Option<String>>,
    next: Mutex<Option<BiometricError>>,
    prompts: Mutex<Vec<Prompt>>,
    cleared: Mutex<usize>,
}

impl Biometrics for FakeBiometrics {
    fn status(&self) -> tauri_plugin_keyvault::Status {
        tauri_plugin_keyvault::Status { available: self.available, kind: "fingerprint".into() }
    }
    fn seal(&self, secret: &str, prompt: &Prompt) -> Result<(), BiometricError> {
        self.prompts.lock().unwrap().push(prompt.clone());
        if let Some(error) = self.next.lock().unwrap().take() {
            return Err(error);
        }
        *self.sealed.lock().unwrap() = Some(secret.to_string());
        Ok(())
    }
    fn unseal(&self, prompt: &Prompt) -> Result<Zeroizing<String>, BiometricError> {
        self.prompts.lock().unwrap().push(prompt.clone());
        if let Some(error) = self.next.lock().unwrap().take() {
            return Err(error);
        }
        self.sealed.lock().unwrap().clone().map(Zeroizing::new).ok_or(BiometricError::Invalidated)
    }
    fn confirm(&self, prompt: &Prompt) -> Result<(), BiometricError> {
        self.prompts.lock().unwrap().push(prompt.clone());
        match self.next.lock().unwrap().take() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
    fn clear(&self) {
        *self.sealed.lock().unwrap() = None;
        *self.cleared.lock().unwrap() += 1;
    }
}

#[test]
fn desktop_offers_password_and_remembers_nothing_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let vault = Vault::new(dir.path(), None);
    let view = vault.view();
    assert_eq!(view.method, Some(Method::Password));
    assert_eq!(view.remembered, None);
    assert!(!dir.path().join(FILE_NAME).exists());
}

#[test]
fn desktop_keystore_is_saved_as_read_and_unlocked_with_its_password() {
    let dir = tempfile::tempdir().unwrap();
    let vault = Vault::new(dir.path(), None);
    let used = Mutex::new(Vec::new());
    let original = r#"{"version":3,"crypto":{"kdf":"scrypt"}}"#;
    let view = vault.remember(ADDRESS, Some(original.into()), None, &exporter(&used), &prompt()).unwrap();
    assert_eq!(view.method, Method::Password);
    assert!(used.lock().unwrap().is_empty(), "an unlocked keystore is saved as it was read, not exported again");

    let text = std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
    assert!(text.contains("\"method\": \"password\"") && text.contains(ADDRESS));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.path().join(FILE_NAME)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "only the user can read the file");
    }
    assert_eq!(vault.view().remembered.unwrap().address, ADDRESS);

    let (input, address) = vault.unlock(Some(secret("keystore password")), &prompt()).unwrap();
    assert_eq!(address, ADDRESS);
    assert_eq!(keystore_of(&input), (original.to_string(), "keystore password".to_string()));
}

#[test]
fn desktop_private_key_needs_a_new_password_of_eight_characters() {
    let dir = tempfile::tempdir().unwrap();
    let vault = Vault::new(dir.path(), None);
    let used = Mutex::new(Vec::new());
    let missing = vault.remember(ADDRESS, None, None, &exporter(&used), &prompt()).unwrap_err();
    assert_eq!(missing.msg.code, "vault.needPassword");
    let short = vault.remember(ADDRESS, None, Some("1234567"), &exporter(&used), &prompt()).unwrap_err();
    assert_eq!(short.msg.code, "app.passwordShort");
    assert!(!dir.path().join(FILE_NAME).exists(), "nothing written when refused");

    vault.remember(ADDRESS, None, Some("correct horse"), &exporter(&used), &prompt()).unwrap();
    assert_eq!(*used.lock().unwrap(), vec!["correct horse".to_string()], "the key was exported with the new password");
    let text = std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
    assert!(!text.contains("correct horse"), "the password itself is never written");

    let refused = vault.unlock(None, &prompt()).unwrap_err();
    assert_eq!(refused.msg.code, "vault.typePassword");
    let (input, _) = vault.unlock(Some(secret("correct horse")), &prompt()).unwrap();
    assert_eq!(keystore_of(&input).1, "correct horse");
}

#[test]
fn forget_deletes_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let vault = Vault::new(dir.path(), None);
    let used = Mutex::new(Vec::new());
    vault.remember(ADDRESS, Some("{}".into()), None, &exporter(&used), &prompt()).unwrap();
    vault.forget();
    assert!(!dir.path().join(FILE_NAME).exists());
    assert_eq!(vault.view().remembered, None);
    assert_eq!(vault.unlock(Some(secret("x")), &prompt()).unwrap_err().msg.code, "vault.none");
}

#[test]
fn a_damaged_file_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(FILE_NAME), "not json").unwrap();
    let vault = Vault::new(dir.path(), None);
    assert_eq!(vault.view().remembered, None);
}

#[test]
fn phone_without_biometrics_cannot_remember() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeBiometrics { available: false, ..Default::default() });
    let vault = Vault::new(dir.path(), Some(fake));
    assert_eq!(vault.view().method, None);
    let used = Mutex::new(Vec::new());
    // Never a password on a phone, even when one is given.
    let refused = vault.remember(ADDRESS, Some("{}".into()), Some("correct horse"), &exporter(&used), &prompt()).unwrap_err();
    assert_eq!(refused.msg.code, "vault.noBiometrics");
    assert!(used.lock().unwrap().is_empty());
}

#[test]
fn phone_seals_a_random_password_behind_biometrics() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeBiometrics { available: true, ..Default::default() });
    let vault = Vault::new(dir.path(), Some(fake.clone() as Arc<dyn Biometrics>));
    assert_eq!(vault.view().method, Some(Method::Biometric));
    assert_eq!(vault.view().biometry, "fingerprint");
    let used = Mutex::new(Vec::new());
    // Even a keystore source is exported again with the random password.
    let view = vault.remember(ADDRESS, Some("{\"original\":1}".into()), Some("ignored"), &exporter(&used), &prompt()).unwrap();
    assert_eq!(view.method, Method::Biometric);
    let random = used.lock().unwrap()[0].clone();
    assert_eq!(random.len(), 64);
    assert!(random.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(fake.sealed.lock().unwrap().as_deref(), Some(random.as_str()), "the random password is what the device seals");
    let text = std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
    assert!(!text.contains(&random) && !text.contains("original"));

    let (input, address) = vault.unlock(None, &prompt()).unwrap();
    assert_eq!(address, ADDRESS);
    assert_eq!(keystore_of(&input).1, random);
    assert_eq!(fake.prompts.lock().unwrap().len(), 2, "sealing and unsealing each showed the prompt");

    // Two remembered keys never get the same password.
    vault.remember(ADDRESS, None, None, &exporter(&used), &prompt()).unwrap();
    assert_ne!(used.lock().unwrap()[1], random);
}

#[test]
fn phone_cancel_keeps_the_remembered_key() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeBiometrics { available: true, ..Default::default() });
    let vault = Vault::new(dir.path(), Some(fake.clone() as Arc<dyn Biometrics>));
    let used = Mutex::new(Vec::new());
    vault.remember(ADDRESS, None, None, &exporter(&used), &prompt()).unwrap();
    *fake.next.lock().unwrap() = Some(BiometricError::Cancelled);
    let error = vault.unlock(None, &prompt()).unwrap_err();
    assert_eq!(error.kind, "cancelled");
    assert_eq!(error.msg.code, "vault.cancelled");
    assert!(vault.view().remembered.is_some());
    *fake.next.lock().unwrap() = Some(BiometricError::Lockout);
    assert_eq!(vault.unlock(None, &prompt()).unwrap_err().msg.code, "vault.lockout");
    assert!(vault.unlock(None, &prompt()).is_ok());
}

#[test]
fn phone_invalidated_seal_forgets_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeBiometrics { available: true, ..Default::default() });
    let vault = Vault::new(dir.path(), Some(fake.clone() as Arc<dyn Biometrics>));
    let used = Mutex::new(Vec::new());
    vault.remember(ADDRESS, None, None, &exporter(&used), &prompt()).unwrap();
    *fake.next.lock().unwrap() = Some(BiometricError::Invalidated);
    assert_eq!(vault.unlock(None, &prompt()).unwrap_err().msg.code, "vault.invalidated");
    assert_eq!(vault.view().remembered, None, "the file is deleted");
    assert_eq!(*fake.cleared.lock().unwrap(), 1, "and the seal cleared");
}

#[test]
fn phone_cancelled_seal_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeBiometrics { available: true, ..Default::default() });
    let vault = Vault::new(dir.path(), Some(fake.clone() as Arc<dyn Biometrics>));
    *fake.next.lock().unwrap() = Some(BiometricError::Cancelled);
    let used = Mutex::new(Vec::new());
    assert!(vault.remember(ADDRESS, None, None, &exporter(&used), &prompt()).is_err());
    assert!(!dir.path().join(FILE_NAME).exists());
}

#[test]
fn the_unlocked_key_must_be_the_remembered_one() {
    assert!(vault::same_address(&ADDRESS.to_lowercase(), ADDRESS).is_ok());
    let error = vault::same_address("0x0000000000000000000000000000000000000001", ADDRESS).unwrap_err();
    assert_eq!(error.msg.code, "vault.mismatch");
}

#[test]
fn phone_biometrics_confirm_one_signature() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeBiometrics { available: true, ..Default::default() });
    let vault = Vault::new(dir.path(), Some(fake.clone() as Arc<dyn Biometrics>));
    // Nothing confirmed yet: no signature without the word.
    assert!(!vault.take_confirmation());
    vault.confirm(&prompt()).unwrap();
    assert_eq!(fake.prompts.lock().unwrap().len(), 1, "the system prompt was shown");
    assert!(vault.take_confirmation(), "one signature may go ahead");
    assert!(!vault.take_confirmation(), "and only one");
    // No key needs to be remembered for it, and nothing is written.
    assert!(!dir.path().join(FILE_NAME).exists());

    // A cancelled or locked-out prompt confirms nothing, and drops an older confirmation.
    vault.confirm(&prompt()).unwrap();
    *fake.next.lock().unwrap() = Some(BiometricError::Cancelled);
    let error = vault.confirm(&prompt()).unwrap_err();
    assert_eq!((error.kind, error.msg.code), ("cancelled", "vault.confirmCancelled"));
    assert!(!vault.take_confirmation());
    *fake.next.lock().unwrap() = Some(BiometricError::Lockout);
    assert_eq!(vault.confirm(&prompt()).unwrap_err().msg.code, "vault.confirmLockout");
    assert!(!vault.take_confirmation());
}

#[test]
fn biometric_confirmation_needs_biometrics() {
    let dir = tempfile::tempdir().unwrap();
    // Desktop: no biometrics at all.
    let desktop = Vault::new(dir.path(), None);
    assert_eq!(desktop.confirm(&prompt()).unwrap_err().msg.code, "vault.noBiometricConfirm");
    assert!(!desktop.take_confirmation());
    // A phone without enrolled biometrics.
    let fake = Arc::new(FakeBiometrics { available: false, ..Default::default() });
    let phone = Vault::new(dir.path(), Some(fake.clone() as Arc<dyn Biometrics>));
    assert_eq!(phone.confirm(&prompt()).unwrap_err().msg.code, "vault.noBiometricConfirm");
    assert!(fake.prompts.lock().unwrap().is_empty(), "no prompt is shown");
    assert!(!phone.take_confirmation());
}
