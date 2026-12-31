use super::*;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::json;
use std::{cell::Cell, time::Instant};

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let p = env::temp_dir().join(format!("ohp-update-{}", relay::token()));
        fs::create_dir(&p).unwrap();
        Self(p)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
const PAYLOAD: &[u8] = b"fixture executable contents";
fn manifest(version: &str, platform: &str) -> (Vec<u8>, String) {
    let key = SigningKey::from_bytes(&relay::random(32).try_into().unwrap());
    let public = STANDARD.encode(key.verifying_key().as_bytes());
    let bytes = serde_json::to_vec(&json!({
        "product":"scientex-ohp","version":version,"ohp":"2.3.0",
        "files":{(platform):format!("{:x}", Sha256::digest(PAYLOAD))}
    }))
    .unwrap();
    let raw=serde_json::to_vec(&json!({"signed":STANDARD.encode(&bytes),"signature":STANDARD.encode(key.sign(&bytes).to_bytes())})).unwrap();
    (raw, public)
}
fn serve(manifest: &[u8], file: &str) -> Result<Vec<u8>> {
    Ok(if file == "stable.json" {
        manifest.to_vec()
    } else {
        PAYLOAD.to_vec()
    })
}
#[test]
fn signature_and_target_are_required_before_downloading() {
    let (raw, key) = manifest("1.10.0", TARGET);
    assert!(Release::signed(&raw, KEY).is_err());
    let mut wrong: Value = serde_json::from_slice(&raw).unwrap();
    wrong["signed"] = json!(STANDARD.encode(b"{}"));
    assert!(Release::signed(&serde_json::to_vec(&wrong).unwrap(), &key).is_err());
    let (raw, key) = manifest("1.10.0", "unknown");
    assert!(Release::signed(&raw, &key).is_err());
    assert!(Release::signed(&vec![b' '; MANIFEST_LIMIT + 1], &key).is_err());
}
#[test]
fn only_new_stable_releases_can_stage() {
    let scratch = Scratch::new();
    let running = stable("1.2.0").unwrap();
    for v in [
        "1.0.0",
        "1.2.0",
        "1.4.0-rc.1",
        "1.2.1+test",
        "../1.9.9",
        "1.01.0",
    ] {
        let (raw, key) = manifest(v, TARGET);
        assert!(
            !check(&scratch.0, &running, &key, |file, _| {
                assert_eq!(file, "stable.json");
                Ok(raw.clone())
            })
            .unwrap_or(false)
        );
    }
    assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 0);
}
#[test]
fn interrupted_or_corrupted_download_never_activates() {
    let scratch = Scratch::new();
    let (raw, key) = manifest("1.10.0", TARGET);
    for damaged in [true, false] {
        assert!(
            check(&scratch.0, &stable("1.2.0").unwrap(), &key, |file, _| {
                if file == "stable.json" {
                    return Ok(raw.clone());
                }
                if damaged {
                    Ok(b"bad data".to_vec())
                } else {
                    bail!("offline")
                }
            })
            .is_err()
        );
    }
    assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 0);
}
#[test]
fn update_is_verified_again_offline_and_failed_versions_are_skipped() {
    let scratch = Scratch::new();
    let (raw, key) = manifest("1.10.0", TARGET);
    let v = stable("1.2.0").unwrap();
    let install = || {
        check(&scratch.0, &v, &key, |file, _| {
            assert!(file == "stable.json" || file == format!("scientex-ohp-1.10.0-{TARGET}.bin"));
            serve(&raw, file)
        })
        .unwrap()
    };
    assert!(install());
    let chosen = || installed(&scratch.0, &v, &key);
    assert_eq!(chosen()[0].version, stable("1.10.0").unwrap());
    let dest = scratch.0.join("1.10.0");
    fs::write(dest.join(EXE), b"tampered").unwrap();
    assert!(chosen().is_empty());
    assert!(install());
    assert_eq!(chosen().len(), 1);
    fs::write(dest.join("failed"), b"").unwrap();
    assert!(chosen().is_empty());
    assert!(!install());
}
#[test]
fn switch_waits_for_selection_approval_print_and_receipt() {
    let scratch = Scratch::new();
    let local = Mutex::new(Local::default());
    let can_switch = || {
        let ran = Cell::new(false);
        when_idle(&scratch.0, &local, || ran.set(true));
        ran.get()
    };
    assert!(can_switch());
    {
        let mut state = local.lock().unwrap();
        assert!(!can_switch());
        state
            .selected
            .insert("ticket".into(), ("id".into(), Instant::now()));
    }
    assert!(!can_switch());
    let status = relay::Status::default();
    *status.lock().unwrap() = relay::State::Pending("ticket".into(), Instant::now());
    {
        let mut state = local.lock().unwrap();
        state.selected.clear();
        state.workers.insert("id".into(), status.clone());
    }
    assert!(!can_switch());
    *status.lock().unwrap() = relay::State::Connected;
    let task = relay::ACTIVITY.read().unwrap();
    assert!(!can_switch());
    let receipt = scratch.0.join("id.receipt");
    fs::write(&receipt, b"pending").unwrap();
    drop(task);
    assert!(!can_switch());
    fs::remove_file(receipt).unwrap();
    assert!(can_switch());
}
