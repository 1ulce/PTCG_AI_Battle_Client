//! サーバ (ルールエンジン) から写した実物の見本 (`docs/wire/samples/`) を、このクライアントの wire の型で読めること、
//! 書き戻すと同じ JSON (値として) になることを確かめる。項目の取りこぼし (未知のキーを読み捨てて、送り返すときに
//! 落とす等) もここで分かる。見本の作り直しはサーバ側で行い、`docs/wire/` をそのまま写す。

use std::path::{Path, PathBuf};

use ptcg_dragapult_bots::wire::protocol::{ClientMessage, ServerMessage};
use serde_json::Value;

fn sample_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).unwrap_or_else(|e| panic!("read {}: {e}", d.display())) {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|x| x == "json") {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn check<T: serde::de::DeserializeOwned + serde::Serialize>(dir: &str) -> usize {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("docs/wire/samples")
        .join(dir);
    let files = sample_files(&root);
    assert!(!files.is_empty(), "見本が無い: {}", root.display());
    let mut failures = Vec::new();
    for f in &files {
        let text = std::fs::read_to_string(f).unwrap();
        let original: Value = serde_json::from_str(&text).unwrap();
        match serde_json::from_value::<T>(original.clone()) {
            Ok(parsed) => {
                let back = serde_json::to_value(&parsed).unwrap();
                if back != original {
                    failures.push(format!("{}: 書き戻すと JSON が変わる", f.display()));
                }
            }
            Err(e) => failures.push(format!("{}: 読めない: {e}", f.display())),
        }
    }
    assert!(
        failures.is_empty(),
        "{} 件 / {} 件で失敗:\n{}",
        failures.len(),
        files.len(),
        failures.join("\n")
    );
    files.len()
}

#[test]
fn every_server_sample_roundtrips_through_client_types() {
    let n = check::<ServerMessage>("server");
    assert!(n > 100, "サーバの見本が少なすぎる ({n} 件)");
}

#[test]
fn every_client_sample_roundtrips_through_client_types() {
    let n = check::<ClientMessage>("client");
    assert!(n > 20, "クライアントの見本が少なすぎる ({n} 件)");
}
