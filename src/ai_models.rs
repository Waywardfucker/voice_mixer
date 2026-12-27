use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_INSTALL: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ModelManifest {
    pub format_version: u32,
    #[serde(default = "default_model_engine")]
    pub engine: String,
    pub id: String,
    pub name: String,
    pub version: String,
    pub license: String,
    pub source: String,
    pub files: Vec<ModelFile>,
}

pub const ENGINE_LEGACY_ONNX: &str = "onnx-rvc-v1";
pub const ENGINE_MAOLAN_RVC: &str = "maolan-rvc-v1";
pub const SHARED_RVC_DIR: &str = ".rvc-shared";
pub const SHARED_HUBERT_FILE: &str = "hubert_v2.bpk";
pub const SHARED_RMVPE_FILE: &str = "rmvpe.bpk";
pub const DOWNLOAD_TEMP_DIR: &str = ".downloads";
pub const OFFICIAL_CATALOG_URL: &str =
    "https://raw.githubusercontent.com/Waywardfucker/voice_mixer/main/models/catalog.json";
pub const CATALOG_PAGE_URL: &str = "https://github.com/Waywardfucker/voice_mixer/tree/main/models";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Catalog {
    pub schema_version: u32,
    #[serde(default)]
    pub models: Vec<CatalogModel>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CatalogModel {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub format: String,
    pub compatibility: CatalogCompatibility,
    pub license: CatalogLicense,
    pub source: CatalogSource,
    #[serde(default)]
    pub authors: Vec<CatalogAuthor>,
    #[serde(default)]
    pub artifacts: Vec<CatalogArtifact>,
    #[serde(default)]
    pub recommended: CatalogRecommended,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct CatalogRecommended {
    pub pitch_shift: f32,
    pub index_rate: f32,
    pub rms_mix_rate: f32,
    pub f0_method: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CatalogCompatibility {
    pub voice_mixer: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CatalogLicense {
    pub spdx: String,
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CatalogSource {
    pub repository: String,
    pub url: String,
    pub release_url: String,
    pub tag: String,
    pub commit: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CatalogAuthor {
    pub name: String,
    #[serde(default)]
    pub github_login: String,
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub profile_url: String,
    #[serde(default)]
    pub roles: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CatalogArtifact {
    pub name: String,
    pub kind: String,
    pub size: u64,
    pub sha256: String,
    pub url: String,
}

pub fn fetch_verified_catalog() -> Result<Vec<CatalogModel>, String> {
    let cache_buster = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or_default();
    let url = format!("{OFFICIAL_CATALOG_URL}?t={cache_buster}");
    let response = crate::net::request_with_retry(|| {
        crate::net::agent()
            .get(&url)
            .set(
                "User-Agent",
                concat!("Voice-Mixer/", env!("CARGO_PKG_VERSION")),
            )
            .set("Accept", "application/json")
            .set("Cache-Control", "no-cache")
            .set("Pragma", "no-cache")
            .timeout(std::time::Duration::from_secs(15))
            .call()
    })
    .map_err(|error| format!("Не удалось загрузить каталог: {error}"))?;
    if response.status() != 200 {
        return Err(format!("GitHub вернул HTTP {}", response.status()));
    }
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("Не удалось прочитать каталог: {error}"))?;
    if bytes.len() > 1024 * 1024 {
        return Err("Каталог моделей слишком большой".into());
    }
    let catalog: Catalog = serde_json::from_slice(&bytes)
        .map_err(|error| format!("Некорректный каталог моделей: {error}"))?;
    validate_catalog(catalog)
}

pub fn validate_catalog(catalog: Catalog) -> Result<Vec<CatalogModel>, String> {
    if catalog.schema_version != 2 {
        return Err("Версия формата каталога моделей не поддерживается".into());
    }
    if catalog.models.len() > 100 {
        return Err("В каталоге слишком много моделей".into());
    }
    let mut ids = HashSet::new();
    for model in &catalog.models {
        if !valid_id(&model.id) || !ids.insert(model.id.clone()) {
            return Err("В каталоге повторяется или некорректен ID модели".into());
        }
        if model.name.trim().is_empty()
            || model.name.chars().count() > 100
            || model.description.chars().count() > 600
            || model.format.chars().count() > 120
            || model.license.spdx.chars().count() > 80
            || model.license.name.chars().count() > 160
            || model.source.repository.chars().count() > 160
            || model.source.tag.chars().count() > 80
            || model.source.commit.len() != 40
            || !model
                .source
                .commit
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        {
            return Err("В каталоге есть слишком длинное или пустое поле".into());
        }
        for url in [
            &model.license.url,
            &model.source.url,
            &model.source.release_url,
        ] {
            if !secure_url(url) {
                return Err("Каталог содержит недопустимую ссылку".into());
            }
        }
        if !matches!(
            model.compatibility.voice_mixer.as_str(),
            "native-package" | "conversion-required"
        ) {
            return Err("Каталог содержит неизвестный тип совместимости".into());
        }
        if model.authors.is_empty() || model.authors.len() > 20 {
            return Err("У модели в каталоге должен быть указан автор".into());
        }
        for author in &model.authors {
            if author.name.trim().is_empty()
                || author.name.chars().count() > 120
                || (!author.profile_url.is_empty() && !secure_url(&author.profile_url))
            {
                return Err("Каталог содержит некорректные данные автора".into());
            }
        }
        if model.artifacts.is_empty() || model.artifacts.len() > 32 {
            return Err("У модели в каталоге нет файлов".into());
        }
        for artifact in &model.artifacts {
            if !valid_catalog_artifact_name(&artifact.name)
                || artifact.size == 0
                || !valid_sha256(&artifact.sha256)
                || !secure_url(&artifact.url)
            {
                return Err("Каталог содержит некорректное описание файла".into());
            }
        }
    }
    Ok(catalog.models)
}

fn secure_url(value: &str) -> bool {
    value.len() <= 600 && value.starts_with("https://") && !value.chars().any(char::is_whitespace)
}

fn default_model_engine() -> String {
    ENGINE_LEGACY_ONNX.into()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ModelFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ModelSettings {
    pub pitch_shift: f32,
    pub index_strength: f32,
    pub source_mix: f32,
    pub protection: f32,
    pub speaker_id: u32,
    pub rms_mix_rate: f32,
}

impl Default for ModelSettings {
    fn default() -> Self {
        Self {
            pitch_shift: 0.0,
            index_strength: 0.0,
            source_mix: 0.0,
            protection: 0.33,
            speaker_id: 0,
            rms_mix_rate: 0.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ModelPreset {
    pub id: String,
    pub model_id: String,
    pub name: String,
    pub settings: ModelSettings,
}

impl Default for ModelPreset {
    fn default() -> Self {
        Self {
            id: String::new(),
            model_id: String::new(),
            name: "Новый пресет".into(),
            settings: ModelSettings::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScannedModel {
    pub directory: PathBuf,
    pub manifest: Option<ModelManifest>,
    pub error: Option<String>,
    /// Исходный RVC-чекпойнт (*.pth), найденный в папке без model.json.
    pub raw_checkpoint: Option<PathBuf>,
}

#[derive(Debug, Clone, Default)]
pub struct InstallProgress {
    pub stage: String,
    pub downloaded: u64,
    pub total: u64,
}

pub type SharedProgress = std::sync::Arc<std::sync::Mutex<InstallProgress>>;

#[derive(Debug, Clone, PartialEq)]
pub enum InstallJob {
    Directory(PathBuf),
    Catalog(CatalogModel),
    RawFolder(PathBuf),
}

#[derive(Debug, Clone, PartialEq)]
pub struct AiVoiceConfig {
    pub model_dir: PathBuf,
    pub pitch_shift: i32,
    pub speaker_id: usize,
    pub rms_mix_rate: f32,
}

#[cfg(test)]
pub fn validate_model_dir(directory: &Path) -> Result<ModelManifest, String> {
    validate_model_dir_with_companions(directory, None)
}

/// Проверяет пакет модели. Для движка maolan-rvc-v1 допускает хранение
/// HuBERT и RMVPE в общем каталоге, если они не входят в сам пакет.
pub fn validate_model_dir_with_companions(
    directory: &Path,
    shared: Option<&Path>,
) -> Result<ModelManifest, String> {
    let dir_meta = fs::symlink_metadata(directory).map_err(|e| e.to_string())?;
    if !dir_meta.is_dir() || dir_meta.file_type().is_symlink() {
        return Err("Папка модели должна быть обычным каталогом".into());
    }
    let manifest_path = directory.join("model.json");
    let manifest_meta = fs::symlink_metadata(&manifest_path).map_err(|_| "Не найден model.json")?;
    if !manifest_meta.is_file() || manifest_meta.file_type().is_symlink() {
        return Err("model.json должен быть обычным файлом".into());
    }
    let text = fs::read_to_string(manifest_path)
        .map_err(|e| format!("Не удалось прочитать model.json: {e}"))?;
    let manifest: ModelManifest =
        serde_json::from_str(&text).map_err(|e| format!("Некорректный model.json: {e}"))?;
    if manifest.format_version != 1 {
        return Err("Версия формата модели не поддерживается".into());
    }
    if !valid_id(&manifest.id) {
        return Err("ID модели должен содержать строчные латинские буквы, цифры и дефис".into());
    }
    if manifest.name.trim().is_empty() || manifest.name.chars().count() > 80 {
        return Err("Название модели должно содержать от 1 до 80 символов".into());
    }
    if manifest.version.trim().is_empty() || manifest.license.trim().is_empty() {
        return Err("Укажите версию модели и её лицензию".into());
    }
    if !(manifest.source.starts_with("https://") || manifest.source == "local") {
        return Err("Источник модели должен быть HTTPS-ссылкой".into());
    }
    if manifest.files.is_empty() || manifest.files.len() > 32 {
        return Err("В manifest должно быть от 1 до 32 файлов".into());
    }

    let mut seen = HashSet::new();
    let mut has_onnx = false;
    let mut has_generator = false;
    let mut has_hubert = false;
    let mut has_rmvpe = false;
    for artifact in &manifest.files {
        if !valid_artifact_name(&artifact.path) || !seen.insert(artifact.path.to_ascii_lowercase())
        {
            return Err("В списке файлов есть недопустимое или повторяющееся имя".into());
        }
        if !valid_sha256(&artifact.sha256) {
            return Err(format!("Некорректный SHA-256 для {}", artifact.path));
        }
        has_onnx |= artifact.path.to_ascii_lowercase().ends_with(".onnx");
        has_generator |= artifact.path == "generator.bpk";
        has_hubert |= artifact.path == "hubert_v2.bpk";
        has_rmvpe |= artifact.path == "rmvpe.bpk";
        let path = directory.join(&artifact.path);
        let metadata = fs::symlink_metadata(&path)
            .map_err(|_| format!("Не найден файл модели {}", artifact.path))?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(format!("{} должен быть обычным файлом", artifact.path));
        }
        if metadata.len() != artifact.size {
            return Err(format!(
                "Размер файла {} не совпадает с manifest",
                artifact.path
            ));
        }
        let actual_hash = file_sha256(&path)
            .map_err(|e| format!("Не удалось проверить {}: {e}", artifact.path))?;
        if !actual_hash.eq_ignore_ascii_case(&artifact.sha256) {
            return Err(format!("SHA-256 файла {} не совпадает", artifact.path));
        }
    }
    match manifest.engine.as_str() {
        ENGINE_LEGACY_ONNX if has_onnx => {}
        ENGINE_MAOLAN_RVC if has_generator => {
            if !seen.contains("generator.json") {
                return Err(
                    "В RVC-пакете отсутствует generator.json с конфигурацией модели".into(),
                );
            }
            let has_shared = |name: &str| {
                shared.is_some_and(|dir| {
                    fs::symlink_metadata(dir.join(name))
                        .is_ok_and(|meta| meta.is_file() && !meta.file_type().is_symlink())
                })
            };
            if !(has_hubert || has_shared(SHARED_HUBERT_FILE))
                || !(has_rmvpe || has_shared(SHARED_RMVPE_FILE))
            {
                return Err(
                    "RVC-пакету нужны generator.bpk, generator.json, hubert_v2.bpk и rmvpe.bpk"
                        .into(),
                );
            }
        }
        ENGINE_LEGACY_ONNX => {
            return Err("В ONNX-пакете должен быть файл .onnx".into());
        }
        ENGINE_MAOLAN_RVC => {
            return Err("RVC-пакету нужен файл generator.bpk".into());
        }
        _ => return Err("Формат движка модели не поддерживается".into()),
    }
    Ok(manifest)
}

pub fn shared_rvc_dir(root: &Path) -> PathBuf {
    root.join(SHARED_RVC_DIR)
}

pub fn scan_installed(root: &Path) -> Vec<ScannedModel> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let shared = shared_rvc_dir(root);
    let mut models = entries
        .filter_map(Result::ok)
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            !name.starts_with('.')
                && entry
                    .file_type()
                    .is_ok_and(|kind| kind.is_dir() && !kind.is_symlink())
        })
        .map(|entry| {
            let directory = entry.path();
            match validate_model_dir_with_companions(&directory, Some(&shared)) {
                Ok(manifest) => ScannedModel {
                    directory,
                    manifest: Some(manifest),
                    error: None,
                    raw_checkpoint: None,
                },
                Err(error) => {
                    let raw_checkpoint = find_raw_rvc_checkpoint(&directory);
                    ScannedModel {
                        directory,
                        manifest: None,
                        error: Some(error),
                        raw_checkpoint,
                    }
                }
            }
        })
        .collect::<Vec<_>>();
    models.sort_by_key(|model| {
        model
            .directory
            .file_name()
            .unwrap_or_default()
            .to_os_string()
    });
    let mut seen_ids = HashSet::new();
    for model in &mut models {
        let duplicate_id = model.manifest.as_ref().and_then(|manifest| {
            (!seen_ids.insert(manifest.id.clone())).then(|| manifest.id.clone())
        });
        if let Some(id) = duplicate_id {
            model.manifest = None;
            model.error = Some(format!("ID модели {id} повторяется в каталоге"));
        }
    }
    models
}

pub fn install_model_dir(source: &Path, root: &Path) -> Result<ModelManifest, String> {
    let shared = shared_rvc_dir(root);
    let manifest = validate_model_dir_with_companions(source, Some(&shared))?;
    fs::create_dir_all(root).map_err(|e| format!("Не удалось создать папку моделей: {e}"))?;
    let target = root.join(&manifest.id);
    if fs::symlink_metadata(&target).is_ok() {
        return Err(format!("Модель {} уже установлена", manifest.id));
    }
    let staging = loop {
        let sequence = NEXT_INSTALL.fetch_add(1, Ordering::Relaxed);
        let candidate = root.join(format!(
            ".installing-{}-{}-{sequence}",
            manifest.id,
            std::process::id()
        ));
        match fs::create_dir(&candidate) {
            Ok(()) => break candidate,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("Не удалось подготовить установку: {error}")),
        }
    };
    let result = (|| {
        fs::copy(source.join("model.json"), staging.join("model.json"))
            .map_err(|e| format!("Не удалось скопировать описание модели: {e}"))?;
        for artifact in &manifest.files {
            fs::copy(source.join(&artifact.path), staging.join(&artifact.path))
                .map_err(|e| format!("Не удалось скопировать {}: {e}", artifact.path))?;
        }
        let installed_manifest = validate_model_dir_with_companions(&staging, Some(&shared))?;
        if fs::symlink_metadata(&target).is_ok() {
            return Err(format!("Модель {} уже установлена", manifest.id));
        }
        fs::rename(&staging, &target)
            .map_err(|e| format!("Не удалось завершить установку: {e}"))?;
        Ok(installed_manifest)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

/// Ищет исходный RVC-чекпойнт (*.pth) в папке, не содержащей model.json.
/// Поиск ограничен двумя уровнями вложенности и не следует по символическим ссылкам.
pub fn find_raw_rvc_checkpoint(directory: &Path) -> Option<PathBuf> {
    fn walk(directory: &Path, depth: usize, visited: &mut usize) -> Option<PathBuf> {
        if *visited >= 64 || depth > 2 {
            return None;
        }
        let entries = fs::read_dir(directory).ok()?;
        *visited += 1;
        let mut best: Option<(u64, PathBuf)> = None;
        let mut subdirs = Vec::new();
        for entry in entries.filter_map(Result::ok) {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            let path = entry.path();
            if kind.is_file() {
                if name.to_ascii_lowercase().ends_with(".pth") {
                    let Ok(meta) = entry.metadata() else {
                        continue;
                    };
                    if meta.len() >= 1_000_000
                        && best.as_ref().is_none_or(|(size, _)| meta.len() > *size)
                    {
                        best = Some((meta.len(), path));
                    }
                }
            } else if kind.is_dir() && depth < 2 {
                subdirs.push(path);
            }
        }
        if let Some((_, path)) = best {
            return Some(path);
        }
        subdirs.sort();
        for subdir in subdirs.into_iter().take(16) {
            if let Some(found) = walk(&subdir, depth + 1, visited) {
                return Some(found);
            }
        }
        None
    }
    let mut visited = 0;
    walk(directory, 0, &mut visited)
}

/// Создаёт model.json для уже подготовленных файлов пакета.
pub fn write_model_manifest(
    directory: &Path,
    engine: &str,
    id: &str,
    name: &str,
    version: &str,
    license: &str,
    source: &str,
    files: &[&str],
) -> Result<ModelManifest, String> {
    let mut entries = Vec::with_capacity(files.len());
    for file in files {
        let path = directory.join(file);
        let metadata =
            fs::symlink_metadata(&path).map_err(|_| format!("Не найден файл модели {file}"))?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(format!("{file} должен быть обычным файлом"));
        }
        entries.push(ModelFile {
            path: (*file).to_string(),
            size: metadata.len(),
            sha256: file_sha256(&path)
                .map_err(|error| format!("Не удалось проверить {file}: {error}"))?,
        });
    }
    let manifest = ModelManifest {
        format_version: 1,
        engine: engine.to_string(),
        id: id.to_string(),
        name: name.to_string(),
        version: version.to_string(),
        license: license.to_string(),
        source: source.to_string(),
        files: entries,
    };
    let mut json = serde_json::to_string_pretty(&manifest)
        .map_err(|error| format!("Не удалось сохранить model.json: {error}"))?;
    json.push('\n');
    fs::write(directory.join("model.json"), json)
        .map_err(|error| format!("Не удалось записать model.json: {error}"))?;
    Ok(manifest)
}

/// Преобразует произвольное имя папки в допустимый ID модели.
pub fn make_model_id(raw: &str) -> String {
    let mut id = String::new();
    let mut last_dash = true;
    for character in raw.chars().flat_map(char::to_lowercase) {
        if id.len() >= 48 {
            break;
        }
        if character.is_ascii_lowercase() || character.is_ascii_digit() {
            id.push(character);
            last_dash = false;
        } else if !last_dash {
            id.push('-');
            last_dash = true;
        }
    }
    let id = id.trim_matches('-').to_string();
    if !id.is_empty() && valid_id(&id) {
        return id;
    }
    let digest = format!("{:x}", Sha256::digest(raw.as_bytes()));
    format!("rvc-{}", &digest[..8])
}

/// Находит распакованные пакеты моделей в перетащенной папке или файле.
/// Поиск ограничен тремя уровнями и не следует по символическим ссылкам.
pub fn discover_model_dirs(path: &Path) -> Vec<PathBuf> {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return Vec::new();
    };
    if metadata.file_type().is_symlink() {
        return Vec::new();
    }
    if metadata.is_file() {
        if path.file_name().and_then(|name| name.to_str()) == Some("model.json") {
            return path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .map(|parent| vec![parent.to_path_buf()])
                .unwrap_or_default();
        }
        return Vec::new();
    }
    if !metadata.is_dir() {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut visited = 0usize;
    discover_model_dirs_inner(path, 0, &mut visited, &mut found);
    found.sort();
    found.truncate(64);
    found
}

fn discover_model_dirs_inner(
    directory: &Path,
    depth: usize,
    visited: &mut usize,
    found: &mut Vec<PathBuf>,
) {
    if *visited >= 512 || found.len() >= 64 {
        return;
    }
    *visited += 1;
    let manifest = directory.join("model.json");
    if fs::symlink_metadata(&manifest).is_ok_and(|meta| meta.is_file() && !meta.is_symlink()) {
        found.push(directory.to_path_buf());
        return;
    }
    if depth >= 3 {
        return;
    }
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut children = entries
        .filter_map(Result::ok)
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            !name.starts_with('.')
                && !matches!(name.as_ref(), "node_modules" | "target")
                && entry
                    .file_type()
                    .is_ok_and(|kind| kind.is_dir() && !kind.is_symlink())
        })
        .map(|entry| entry.path())
        .collect::<Vec<_>>();
    children.sort();
    for child in children {
        discover_model_dirs_inner(&child, depth + 1, visited, found);
        if *visited >= 512 || found.len() >= 64 {
            break;
        }
    }
}

pub fn normalize_presets(presets: &mut Vec<ModelPreset>) {
    let mut ids = HashSet::new();
    presets.retain_mut(|preset| {
        preset.id = preset.id.trim().to_ascii_lowercase();
        preset.model_id = preset.model_id.trim().to_ascii_lowercase();
        preset.name = preset.name.trim().chars().take(64).collect();
        if !valid_id(&preset.id)
            || !valid_id(&preset.model_id)
            || preset.name.is_empty()
            || !ids.insert(preset.id.clone())
        {
            return false;
        }
        preset.settings.pitch_shift = finite_clamp(preset.settings.pitch_shift, -12.0, 12.0, 0.0);
        preset.settings.index_strength =
            finite_clamp(preset.settings.index_strength, 0.0, 1.0, 0.0);
        preset.settings.source_mix = finite_clamp(preset.settings.source_mix, 0.0, 1.0, 0.0);
        preset.settings.protection = finite_clamp(preset.settings.protection, 0.0, 0.5, 0.33);
        preset.settings.speaker_id = preset.settings.speaker_id.min(255);
        preset.settings.rms_mix_rate = finite_clamp(preset.settings.rms_mix_rate, 0.0, 1.0, 0.0);
        true
    });
}

fn finite_clamp(value: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && id.as_bytes()[0].is_ascii_lowercase()
}

fn valid_artifact_name(name: &str) -> bool {
    let lowercase = name.to_ascii_lowercase();
    !name.is_empty()
        && name.len() <= 120
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        && !name.starts_with('.')
        && lowercase != "model.json"
        && Path::new(name).components().count() == 1
        && [".onnx", ".index", ".bin", ".json", ".txt", ".bpk"]
            .iter()
            .any(|suffix| lowercase.ends_with(suffix))
}

fn valid_catalog_artifact_name(name: &str) -> bool {
    valid_artifact_name(name) || (valid_plain_artifact_name(name) && name.ends_with(".pth"))
}

fn valid_plain_artifact_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 160
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        && !name.starts_with('.')
        && Path::new(name).components().count() == 1
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn file_sha256(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 1024 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn temporary_dir(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "voice-mixer-ai-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn digest(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    fn write_manifest(folder: &Path, filename: &str, bytes: &[u8]) {
        fs::write(folder.join(filename), bytes).unwrap();
        let manifest = serde_json::json!({
            "format_version": 1,
            "id": "sample-voice",
            "name": "Sample Voice",
            "version": "1.0.0",
            "license": "CC-BY-4.0",
            "source": "https://github.com/example/sample-voice",
            "files": [{ "path": filename, "size": bytes.len(), "sha256": digest(bytes) }]
        });
        fs::write(
            folder.join("model.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn accepts_installed_model_only_when_file_hash_and_size_match() {
        let folder = temporary_dir("valid");
        write_manifest(&folder, "voice.onnx", b"model bytes");
        let result = validate_model_dir(&folder).unwrap();
        assert_eq!(result.id, "sample-voice");
        assert_eq!(result.name, "Sample Voice");
        let _ = fs::remove_dir_all(folder);
    }

    #[test]
    fn rejects_model_manifest_with_path_traversal() {
        let folder = temporary_dir("traversal");
        let manifest = serde_json::json!({
            "format_version": 1,
            "id": "sample-voice",
            "name": "Sample Voice",
            "version": "1.0.0",
            "license": "CC-BY-4.0",
            "source": "https://github.com/example/sample-voice",
            "files": [{ "path": "../outside.onnx", "size": 1, "sha256": digest(b"x") }]
        });
        fs::write(
            folder.join("model.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        assert!(validate_model_dir(&folder).is_err());
        let _ = fs::remove_dir_all(folder);
    }

    #[test]
    fn rejects_model_when_installed_file_hash_is_wrong() {
        let folder = temporary_dir("wrong-hash");
        write_manifest(&folder, "voice.onnx", b"trusted bytes");
        fs::write(folder.join("voice.onnx"), b"changed bytes").unwrap();
        assert!(validate_model_dir(&folder).unwrap_err().contains("SHA-256"));
        let _ = fs::remove_dir_all(folder);
    }

    #[test]
    fn marks_only_one_copy_of_a_model_id_as_installed() {
        let root = temporary_dir("duplicate-id");
        for name in ["first", "second"] {
            let folder = root.join(name);
            fs::create_dir_all(&folder).unwrap();
            write_manifest(&folder, "voice.onnx", b"same model");
        }
        let scanned = scan_installed(&root);
        assert_eq!(
            scanned
                .iter()
                .filter(|model| model.manifest.is_some())
                .count(),
            1
        );
        assert_eq!(
            scanned
                .iter()
                .filter(|model| model
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("повторяется")))
                .count(),
            1
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn installs_verified_model_to_managed_folder_and_rejects_duplicate_id() {
        let root = temporary_dir("install-root");
        let source = temporary_dir("install-source");
        write_manifest(&source, "voice.onnx", b"verified model");
        let installed = install_model_dir(&source, &root).unwrap();
        assert_eq!(installed.id, "sample-voice");
        assert_eq!(
            fs::read(root.join("sample-voice/voice.onnx")).unwrap(),
            b"verified model"
        );
        assert!(install_model_dir(&source, &root)
            .unwrap_err()
            .contains("уже установлена"));
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        let _ = fs::remove_dir_all(root);
        let _ = fs::remove_dir_all(source);
    }

    #[test]
    fn discovers_dropped_model_folders_without_following_links() {
        let root = temporary_dir("discover");
        let nested = root.join("archives").join("voice-pack");
        fs::create_dir_all(&nested).unwrap();
        write_manifest(&nested, "voice.onnx", b"verified model");
        let found = discover_model_dirs(&root);
        assert_eq!(found, vec![nested.clone()]);
        assert_eq!(
            discover_model_dirs(&nested.join("model.json")),
            vec![nested]
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn model_packages_cannot_contain_install_scripts() {
        assert!(!valid_artifact_name("install.sh"));
        assert!(!valid_artifact_name("setup.ps1"));
        assert!(!valid_artifact_name("prepare.py"));
        assert!(!valid_artifact_name("model.jar"));
        assert!(valid_artifact_name("voice.onnx"));
        assert!(valid_artifact_name("voice.index"));
        assert!(valid_artifact_name("generator.bpk"));
    }

    #[test]
    fn accepts_rvc_cpu_bundle_with_all_local_inference_assets() {
        let folder = temporary_dir("maolan-rvc");
        let files = [
            ("generator.bpk", b"generator".as_slice()),
            ("generator.json", b"{}".as_slice()),
            ("hubert_v2.bpk", b"hubert".as_slice()),
            ("rmvpe.bpk", b"rmvpe".as_slice()),
        ];
        let listed = files
            .iter()
            .map(|(name, bytes)| {
                fs::write(folder.join(name), bytes).unwrap();
                serde_json::json!({
                    "path": name,
                    "size": bytes.len(),
                    "sha256": digest(bytes),
                })
            })
            .collect::<Vec<_>>();
        fs::write(
            folder.join("model.json"),
            serde_json::to_vec(&serde_json::json!({
                "format_version": 1,
                "engine": ENGINE_MAOLAN_RVC,
                "id": "cpu-sample",
                "name": "CPU Sample",
                "version": "1.0.0",
                "license": "CC-BY-4.0",
                "source": "https://github.com/example/voice",
                "files": listed,
            }))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            validate_model_dir(&folder).unwrap().engine,
            ENGINE_MAOLAN_RVC
        );
        let _ = fs::remove_dir_all(folder);
    }

    #[test]
    fn rejects_incomplete_rvc_cpu_bundle() {
        let folder = temporary_dir("incomplete-rvc");
        write_manifest(&folder, "voice.onnx", b"onnx");
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(folder.join("model.json")).unwrap()).unwrap();
        manifest["engine"] = serde_json::Value::String(ENGINE_MAOLAN_RVC.into());
        fs::write(
            folder.join("model.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        assert!(validate_model_dir(&folder)
            .unwrap_err()
            .contains("generator.bpk"));
        let _ = fs::remove_dir_all(folder);
    }

    #[test]
    fn normalizes_model_presets_and_discards_duplicate_or_invalid_ids() {
        let mut presets = vec![
            ModelPreset {
                id: "warm".into(),
                model_id: "sample-voice".into(),
                name: "Warm".into(),
                settings: ModelSettings {
                    pitch_shift: 40.0,
                    index_strength: f32::NAN,
                    source_mix: 0.4,
                    protection: -2.0,
                    ..Default::default()
                },
            },
            ModelPreset {
                id: "warm".into(),
                model_id: "sample-voice".into(),
                name: "Duplicate".into(),
                ..Default::default()
            },
            ModelPreset {
                id: "../bad".into(),
                model_id: "sample-voice".into(),
                name: "Unsafe".into(),
                ..Default::default()
            },
        ];
        normalize_presets(&mut presets);
        assert_eq!(presets.len(), 1);
        assert_eq!(presets[0].settings.pitch_shift, 12.0);
        assert_eq!(presets[0].settings.index_strength, 0.0);
        assert_eq!(presets[0].settings.protection, 0.0);
        assert_eq!(presets[0].settings.rms_mix_rate, 0.0);
    }

    #[test]
    fn checked_in_catalog_is_valid_and_attributes_each_model() {
        let catalog: Catalog = serde_json::from_str(include_str!("../models/catalog.json"))
            .expect("checked-in catalog must be valid JSON");
        let models = validate_catalog(catalog).expect("checked-in catalog must pass validation");
        assert!(models.len() >= 3);
        assert!(models
            .iter()
            .all(|model| model.authors.iter().any(|author| !author.tag.is_empty())));
    }

    #[test]
    fn catalog_rejects_insecure_links() {
        let mut catalog: Catalog =
            serde_json::from_str(include_str!("../models/catalog.json")).unwrap();
        catalog.models[0].source.release_url = "http://example.test/model".into();
        assert!(validate_catalog(catalog)
            .unwrap_err()
            .contains("недопустимую ссылку"));
    }

    #[test]
    fn catalog_request_bypasses_stale_cdn_cache() {
        let url = format!("{OFFICIAL_CATALOG_URL}?t={}", 1_797_000_000_123_u128);
        assert!(url.starts_with("https://raw.githubusercontent.com/"));
        assert!(url.ends_with("?t=1797000000123"));
    }

    fn write_rvc_package(folder: &Path) {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join("generator.bpk"), b"generator").unwrap();
        fs::write(folder.join("generator.json"), b"{}").unwrap();
        let manifest = write_model_manifest(
            folder,
            ENGINE_MAOLAN_RVC,
            "sample-rvc",
            "Sample RVC",
            "1.0.0",
            "MIT",
            "https://github.com/example/sample-rvc/releases/tag/v1.0.0",
            &["generator.bpk", "generator.json"],
        )
        .unwrap();
        assert_eq!(manifest.files.len(), 2);
    }

    #[test]
    fn rvc_package_uses_shared_hubert_and_rmvpe_when_missing_inside_model() {
        let root = temporary_dir("rvc-shared");
        let shared = shared_rvc_dir(&root);
        fs::create_dir_all(&shared).unwrap();
        fs::write(shared.join(SHARED_HUBERT_FILE), b"hubert").unwrap();
        fs::write(shared.join(SHARED_RMVPE_FILE), b"rmvpe").unwrap();
        let model = root.join("sample-rvc");
        write_rvc_package(&model);
        let manifest = validate_model_dir_with_companions(&model, Some(&shared)).unwrap();
        assert_eq!(manifest.engine, ENGINE_MAOLAN_RVC);
        assert!(validate_model_dir(&model).is_err());
        let scanned = scan_installed(&root);
        assert!(scanned.iter().any(|item| item.manifest.is_some()));
        assert!(!scanned
            .iter()
            .any(|item| item.directory.ends_with(SHARED_RVC_DIR)));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn detects_raw_rvc_checkpoints_inside_model_folders() {
        let root = temporary_dir("raw-rvc");
        let nested = root.join("lil_uzi_vert_37K_1000").join("nested");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("uzi.pth"), vec![0u8; 1_100_000]).unwrap();
        fs::write(nested.join("small.pth"), b"tiny").unwrap();
        fs::write(nested.join("added.index"), b"index").unwrap();
        let found = find_raw_rvc_checkpoint(&root.join("lil_uzi_vert_37K_1000")).unwrap();
        assert_eq!(found.file_name().unwrap(), "uzi.pth");
        let scanned = scan_installed(&root);
        assert_eq!(scanned.len(), 1);
        assert!(scanned[0].raw_checkpoint.is_some());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn makes_safe_model_ids_from_folder_names() {
        assert_eq!(make_model_id("RVCShawnMendes350"), "rvcshawnmendes350");
        assert_eq!(
            make_model_id("lil_uzi_vert_37K_1000"),
            "lil-uzi-vert-37k-1000"
        );
        assert!(make_model_id("Голос").starts_with("rvc-"));
        assert!(make_model_id("...").starts_with("rvc-"));
        assert!(valid_id(&make_model_id("Some Model!")));
    }
}
