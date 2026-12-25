use std::fs;
use std::io;

use tempfile::TempDir;

use crate::model::{RootKind, RootSpec};

/// Builds a self-contained synthetic multi-root fixture inside a temporary directory.
/// Dropping the returned `TempDir` removes all demo files with no persistent side effects.
pub fn create_demo_fixture() -> io::Result<(TempDir, Vec<RootSpec>)> {
    let temp_dir = tempfile::Builder::new()
        .prefix("modelcache-lens-demo-")
        .tempdir()?;
    let base = temp_dir.path();

    let ollama_root = base.join("ollama");
    let hf_root = base.join("hf");
    let lmstudio_root = base.join("lmstudio");
    let llamacpp_root = base.join("llamacpp");

    let shared_weights = vec![0x42u8; 8192];
    let distinct_same_size = vec![0x24u8; 8192];
    let config_bytes = br#"{"architecture":"demo-gguf"}"#;
    let unref_blob_bytes = vec![0x99u8; 4096];

    // Ollama cache with manifest digest refs, one referenced blob, one missing ref, and one unreferenced blob.
    let ollama_blobs = ollama_root.join("blobs");
    let ollama_manifests = ollama_root.join("manifests/registry.ollama.ai/library/demo");
    fs::create_dir_all(&ollama_blobs)?;
    fs::create_dir_all(&ollama_manifests)?;
    let blob_digest_hex = "1111111111111111111111111111111111111111111111111111111111111111";
    let cfg_digest_hex = "2222222222222222222222222222222222222222222222222222222222222222";
    let unref_digest_hex = "3333333333333333333333333333333333333333333333333333333333333333";
    fs::write(
        ollama_blobs.join(format!("sha256-{blob_digest_hex}")),
        &shared_weights,
    )?;
    fs::write(
        ollama_blobs.join(format!("sha256-{cfg_digest_hex}")),
        config_bytes,
    )?;
    fs::write(
        ollama_blobs.join(format!("sha256-{unref_digest_hex}")),
        &unref_blob_bytes,
    )?;
    let manifest_json = format!(
        r#"{{"config":{{"digest":"sha256:{cfg_digest_hex}"}},"layers":[{{"digest":"sha256:{blob_digest_hex}"}}]}}"#
    );
    fs::write(ollama_manifests.join("latest"), manifest_json)?;

    // Hugging Face cache with a blob and a valid snapshot reference inside the root.
    let hf_blobs = hf_root.join("models--demo--tiny/blobs");
    let hf_snap = hf_root.join("models--demo--tiny/snapshots/rev001");
    fs::create_dir_all(&hf_blobs)?;
    fs::create_dir_all(&hf_snap)?;
    let hf_blob_path = hf_blobs.join("blob-shared-weights");
    fs::write(&hf_blob_path, &shared_weights)?;
    fs::write(hf_blobs.join("blob-unreferenced"), &unref_blob_bytes)?;
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            "../../blobs/blob-shared-weights",
            hf_snap.join("model.safetensors"),
        )?;
    }
    #[cfg(not(unix))]
    {
        fs::write(hf_snap.join("model.safetensors"), &shared_weights)?;
    }

    // LM Studio root with a distinct same-size file and a hardlink.
    fs::create_dir_all(&lmstudio_root)?;
    let primary_gguf = lmstudio_root.join("demo-q4.gguf");
    fs::write(&primary_gguf, &distinct_same_size)?;
    let _ = fs::hard_link(&primary_gguf, lmstudio_root.join("demo-q4-hardlink.gguf"));

    // llama.cpp root with an exact duplicate of the shared weights.
    fs::create_dir_all(&llamacpp_root)?;
    fs::write(llamacpp_root.join("demo-weights.gguf"), &shared_weights)?;

    let roots = vec![
        RootSpec::new(RootKind::Ollama, ollama_root),
        RootSpec::new(RootKind::Hf, hf_root),
        RootSpec::new(RootKind::LmStudio, lmstudio_root),
        RootSpec::new(RootKind::LlamaCpp, llamacpp_root),
    ];

    Ok((temp_dir, roots))
}
