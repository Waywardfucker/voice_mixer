//! Загрузка исходных RVC-моделей и их преобразование в локальный пакет
//! Voice Mixer без ручных действий: скачивание, SHA-256, конвертация в .bpk,
//! общие файлы HuBERT и RMVPE, model.json и установка.

use crate::ai_models::{self, CatalogModel, ModelManifest, SharedProgress, ENGINE_MAOLAN_RVC};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_STAGING: AtomicU64 = AtomicU64::new(1);

/// Официальные репозитории maolan-vocal на Hugging Face и зеркало на случай
/// недоступности основного домена.
const HUBERT_URLS: [&str; 2] = [
    "https://huggingface.co/maolandaw/HuBERT/resolve/main/hubert_v2.bpk",
    "https://hf-mirror.com/maolandaw/HuBERT/resolve/main/hubert_v2.bpk",
];
const HUBERT_SIZE: u64 = 378_293_504;
const HUBERT_SHA256: &str = "fdd4b5885b3bd37b70b2d1359e0327e88ec1819cd81bf8071277005a53086dfc";

const RMVPE_URLS: [&str; 2] = [
    "https://huggingface.co/maolandaw/RMVPE/resolve/main/rmvpe.bpk",
    "https://hf-mirror.com/maolandaw/RMVPE/resolve/main/rmvpe.bpk",
];
const RMVPE_SIZE: u64 = 362_014_720;
const RMVPE_SHA256: &str = "f57526d9414872f26d3cfb9b2ba4e3a799d3ecedcd91cd38be207d510092ed43";

fn user_agent() -> String {
    format!("Voice-Mixer/{}", env!("CARGO_PKG_VERSION"))
}

fn set_stage(progress: &SharedProgress, stage: impl Into<String>, total: u64) {
    if let Ok(mut state) = progress.lock() {
        state.stage = stage.into();
        state.downloaded = 0;
        state.total = total;
    }
}

fn set_download(progress: &SharedProgress, downloaded: u64, total: u64) {
    if let Ok(mut state) = progress.lock() {
        state.downloaded = downloaded;
        state.total = total;
    }
}

fn partial_path(destination: &Path) -> PathBuf {
    let mut name = destination
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    name.push(".part");
    destination.with_file_name(name)
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = File::open(path)
        .map_err(|error| format!("Не удалось открыть {}: {error}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("Не удалось прочитать {}: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn file_matches(path: &Path, expected_size: u64, expected_sha256: &str) -> bool {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return false;
    };
    metadata.is_file()
        && metadata.len() == expected_size
        && sha256_file(path).is_ok_and(|digest| digest.eq_ignore_ascii_case(expected_sha256))
}

fn download_once(
    url: &str,
    partial: &Path,
    expected_size: u64,
    expected_sha256: &str,
    label: &str,
    progress: &SharedProgress,
) -> Result<(), String> {
    set_download(progress, 0, expected_size);
    let agent = crate::net::agent();
    let response = crate::net::request_with_retry(|| {
        agent
            .get(url)
            .set("User-Agent", &user_agent())
            .set("Accept", "*/*")
            .call()
    })
    .map_err(|error| format!("Не удалось скачать {label}: {error}"))?;
    if response.status() != 200 {
        return Err(format!(
            "Не удалось скачать {label}: HTTP {}",
            response.status()
        ));
    }
    let mut reader = response.into_reader();
    let mut file =
        File::create(partial).map_err(|error| format!("Не удалось создать {label}: {error}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|error| format!("Загрузка {label} прервана: {error}"))?;
        if read == 0 {
            break;
        }
        total += read as u64;
        if total > expected_size {
            return Err(format!("Файл {label} больше ожидаемого размера"));
        }
        file.write_all(&buffer[..read])
            .map_err(|error| format!("Не удалось записать {label}: {error}"))?;
        hasher.update(&buffer[..read]);
        set_download(progress, total, expected_size);
    }
    let _ = file.sync_all();
    if total != expected_size {
        return Err(format!(
            "Загрузка {label} неполная: {total} из {expected_size} байт"
        ));
    }
    let digest = format!("{:x}", hasher.finalize());
    if !digest.eq_ignore_ascii_case(expected_sha256) {
        return Err(format!("SHA-256 файла {label} не совпадает"));
    }
    Ok(())
}

fn download_verified(
    urls: &[&str],
    destination: &Path,
    expected_size: u64,
    expected_sha256: &str,
    label: &str,
    progress: &SharedProgress,
) -> Result<(), String> {
    if file_matches(destination, expected_size, expected_sha256) {
        return Ok(());
    }
    let _ = fs::remove_file(destination);
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("Не удалось создать папку для {label}: {error}"))?;
    }
    let partial = partial_path(destination);
    let stage = format!(
        "Скачиваем {label} ({:.0} МБ)…",
        expected_size as f64 / 1_048_576.0
    );
    let mut last_error = String::new();
    for url in urls {
        set_stage(progress, stage.clone(), expected_size);
        match download_once(
            url,
            &partial,
            expected_size,
            expected_sha256,
            label,
            progress,
        ) {
            Ok(()) => {
                if fs::symlink_metadata(destination).is_ok() {
                    let _ = fs::remove_file(destination);
                }
                fs::rename(&partial, destination)
                    .map_err(|error| format!("Не удалось сохранить {label}: {error}"))?;
                return Ok(());
            }
            Err(error) => {
                let _ = fs::remove_file(&partial);
                last_error = error;
            }
        }
    }
    Err(last_error)
}

/// Скачивает HuBERT и RMVPE один раз для всех RVC-моделей в общий каталог.
pub fn ensure_shared_companions(root: &Path, progress: &SharedProgress) -> Result<(), String> {
    let shared = ai_models::shared_rvc_dir(root);
    fs::create_dir_all(&shared)
        .map_err(|error| format!("Не удалось создать папку общих файлов RVC: {error}"))?;
    download_verified(
        &HUBERT_URLS,
        &shared.join(ai_models::SHARED_HUBERT_FILE),
        HUBERT_SIZE,
        HUBERT_SHA256,
        "HuBERT",
        progress,
    )?;
    download_verified(
        &RMVPE_URLS,
        &shared.join(ai_models::SHARED_RMVPE_FILE),
        RMVPE_SIZE,
        RMVPE_SHA256,
        "RMVPE",
        progress,
    )?;
    Ok(())
}

fn create_staging(root: &Path, id: &str) -> Result<PathBuf, String> {
    loop {
        let sequence = NEXT_STAGING.fetch_add(1, Ordering::Relaxed);
        let candidate = root.join(format!(
            ".installing-{id}-{}-{sequence}",
            std::process::id()
        ));
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("Не удалось подготовить установку: {error}")),
        }
    }
}

const EOCD_SIGNATURE: [u8; 4] = *b"PK\x05\x06";
const ZIP64_EOCD_SIGNATURE: [u8; 4] = *b"PK\x06\x06";
const ZIP64_LOCATOR_SIGNATURE: [u8; 4] = *b"PK\x06\x07";
const EOCD_SIZE: u64 = 22;
const ZIP64_TAIL_SIZE: u64 = 56 + 20;
const MAX_ZIP_COMMENT: u64 = 65_535;

/// Некоторые архивы PyTorch заканчиваются полным ZIP64-блоком, хотя все
/// 32-битные поля основного EOCD валидны. Читатель pytorch-reader (zip 9.10)
/// в этом случае может принять вторую запись центрального каталога за его
/// начало. Для преобразования убираем лишний ZIP64-финал во временной копии:
/// смещения внутри архива при этом не меняются.
fn normalized_zip_checkpoint(pth: &Path, staging: &Path) -> Result<Option<PathBuf>, String> {
    let mut source =
        File::open(pth).map_err(|error| format!("Не удалось открыть модель: {error}"))?;
    let length = source
        .metadata()
        .map_err(|error| format!("Не удалось прочитать размер модели: {error}"))?
        .len();
    let tail_limit = EOCD_SIZE + MAX_ZIP_COMMENT + ZIP64_TAIL_SIZE;
    if length < EOCD_SIZE {
        return Ok(None);
    }
    let tail_length = length.min(tail_limit);
    let tail_start = length - tail_length;
    let mut tail = vec![0u8; tail_length as usize];
    source
        .seek(SeekFrom::Start(tail_start))
        .and_then(|_| source.read_exact(&mut tail))
        .map_err(|error| format!("Не удалось прочитать файл модели: {error}"))?;

    let mut eocd_index = None;
    let search_start = tail.len().saturating_sub(EOCD_SIZE as usize);
    for index in (0..=search_start).rev() {
        if tail[index..index + 4] != EOCD_SIGNATURE {
            continue;
        }
        let comment_length = u16::from_le_bytes([tail[index + 20], tail[index + 21]]) as usize;
        if index + EOCD_SIZE as usize + comment_length == tail.len() {
            eocd_index = Some(index);
            break;
        }
    }
    let Some(index) = eocd_index else {
        return Ok(None);
    };

    let disk_number = u16::from_le_bytes([tail[index + 4], tail[index + 5]]);
    let directory_disk = u16::from_le_bytes([tail[index + 6], tail[index + 7]]);
    let files_on_disk = u16::from_le_bytes([tail[index + 8], tail[index + 9]]);
    let total_files = u16::from_le_bytes([tail[index + 10], tail[index + 11]]);
    let directory_size =
        u32::from_le_bytes(tail[index + 12..index + 16].try_into().unwrap_or_default());
    let directory_offset =
        u32::from_le_bytes(tail[index + 16..index + 20].try_into().unwrap_or_default());
    if disk_number != 0
        || directory_disk != 0
        || files_on_disk == u16::MAX
        || total_files == u16::MAX
        || directory_size == u32::MAX
        || directory_offset == u32::MAX
    {
        return Ok(None);
    }
    // Нужен ровно канонический хвост: ZIP64 EOCD, локатор, EOCD без комментария.
    if index < ZIP64_TAIL_SIZE as usize || index + 22 != tail.len() {
        return Ok(None);
    }
    let zip64_index = index - ZIP64_TAIL_SIZE as usize;
    if tail[zip64_index..zip64_index + 4] != ZIP64_EOCD_SIGNATURE
        || tail[index - 20..index - 16] != ZIP64_LOCATOR_SIGNATURE
    {
        return Ok(None);
    }
    let record_size = u64::from_le_bytes(
        tail[zip64_index + 4..zip64_index + 12]
            .try_into()
            .unwrap_or_default(),
    );
    let zip64_disk = u32::from_le_bytes(
        tail[zip64_index + 16..zip64_index + 20]
            .try_into()
            .unwrap_or_default(),
    );
    let zip64_directory_disk = u32::from_le_bytes(
        tail[zip64_index + 20..zip64_index + 24]
            .try_into()
            .unwrap_or_default(),
    );
    let locator_directory_disk =
        u32::from_le_bytes(tail[index - 16..index - 12].try_into().unwrap_or_default());
    let locator_zip64_offset =
        u64::from_le_bytes(tail[index - 12..index - 4].try_into().unwrap_or_default());
    let locator_disks = u32::from_le_bytes(tail[index - 4..index].try_into().unwrap_or_default());
    let zip64_position = tail_start + zip64_index as u64;
    if record_size != 44
        || zip64_disk != 0
        || zip64_directory_disk != 0
        || locator_directory_disk != 0
        || locator_disks != 1
        || locator_zip64_offset != zip64_position
    {
        return Ok(None);
    }
    let zip64_files_on_disk = u64::from_le_bytes(
        tail[zip64_index + 24..zip64_index + 32]
            .try_into()
            .unwrap_or_default(),
    );
    let zip64_files = u64::from_le_bytes(
        tail[zip64_index + 32..zip64_index + 40]
            .try_into()
            .unwrap_or_default(),
    );
    let zip64_directory_size = u64::from_le_bytes(
        tail[zip64_index + 40..zip64_index + 48]
            .try_into()
            .unwrap_or_default(),
    );
    let zip64_directory_offset = u64::from_le_bytes(
        tail[zip64_index + 48..zip64_index + 56]
            .try_into()
            .unwrap_or_default(),
    );
    // 32-битный EOCD должен полностью совпадать с ZIP64-записью.
    if zip64_files_on_disk != u64::from(files_on_disk)
        || zip64_files != u64::from(total_files)
        || zip64_directory_size != u64::from(directory_size)
        || zip64_directory_offset != u64::from(directory_offset)
    {
        return Ok(None);
    }
    // EOCD32 должен начинаться вплотную за ZIP64-хвостом, а центральный каталог — за ZIP64 EOCD.
    if directory_offset
        .checked_add(directory_size)
        .map(|end| u64::from(end) != zip64_position)
        .unwrap_or(true)
    {
        return Ok(None);
    }

    let normalized = staging.join("checkpoint-normalized.pth");
    let write_result = (|| -> std::io::Result<()> {
        let mut destination = File::create(&normalized)?;
        source.seek(SeekFrom::Start(0))?;
        std::io::copy(&mut (&mut source).take(zip64_position), &mut destination)?;
        source.seek(SeekFrom::Start(tail_start + index as u64))?;
        std::io::copy(&mut source, &mut destination)?;
        destination.sync_all()
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&normalized);
        return Err(format!(
            "Не удалось подготовить модель к преобразованию: {error}"
        ));
    }
    Ok(Some(normalized))
}

fn convert_checkpoint(pth: &Path, staging: &Path) -> Result<(), String> {
    use maolan_vocal::burn_rvc::{convert_rvc_to_burnpack, RvcConversionOptions};

    let output = staging.join("generator.bpk");
    let normalized = normalized_zip_checkpoint(pth, staging)?;
    let source = normalized.as_deref().unwrap_or(pth);
    let result = convert_rvc_to_burnpack(source, &output, RvcConversionOptions::default());
    if let Some(normalized) = normalized {
        let _ = fs::remove_file(normalized);
    }
    result.map_err(|error| format!("Не удалось преобразовать модель: {error:#}"))?;
    if !staging.join("generator.json").is_file() {
        return Err("Преобразование не создало generator.json".into());
    }
    Ok(())
}

fn finalize_install(staging: &Path, target: &Path, root: &Path) -> Result<ModelManifest, String> {
    let shared = ai_models::shared_rvc_dir(root);
    let manifest = ai_models::validate_model_dir_with_companions(staging, Some(&shared))?;
    if fs::symlink_metadata(target).is_ok() {
        let id = target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        return Err(format!("Модель {id} уже установлена"));
    }
    fs::rename(staging, target)
        .map_err(|error| format!("Не удалось завершить установку: {error}"))?;
    Ok(manifest)
}

fn same_directory(first: &Path, second: &Path) -> bool {
    let (Ok(first), Ok(second)) = (fs::canonicalize(first), fs::canonicalize(second)) else {
        return false;
    };
    #[cfg(windows)]
    {
        first
            .to_string_lossy()
            .eq_ignore_ascii_case(&second.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        first == second
    }
}

fn is_strictly_inside(root: &Path, folder: &Path) -> bool {
    let (Ok(root), Ok(folder)) = (fs::canonicalize(root), fs::canonicalize(folder)) else {
        return false;
    };
    if same_directory(&root, &folder) {
        return false;
    }
    #[cfg(windows)]
    {
        let root = root.to_string_lossy().to_ascii_lowercase();
        let folder = folder.to_string_lossy().to_ascii_lowercase();
        let prefix = if root.ends_with('\\') {
            root
        } else {
            format!("{root}\\")
        };
        folder.starts_with(&prefix)
    }
    #[cfg(not(windows))]
    {
        folder.starts_with(&root)
    }
}

/// Подбирает свободный ID. Если исходная папка уже лежит в каталоге моделей
/// под тем же именем (например, RVCShawnMendes350), она будет заменена
/// установленным пакетом после успешной конвертации.
fn unique_raw_model_id(root: &Path, base: &str, source: &Path) -> String {
    let mut id = base.to_string();
    let mut suffix = 2u32;
    loop {
        let candidate = root.join(&id);
        if fs::symlink_metadata(&candidate).is_err() || same_directory(&candidate, source) {
            return id;
        }
        id = format!("{base}-{suffix}");
        suffix += 1;
    }
}

/// Исходная папка, лежащая внутри каталога моделей, скрывается в служебной
/// папке, чтобы после конвертации пользователь видел только готовую модель.
/// Исходные файлы при этом сохраняются.
fn hide_original_inside_root(root: &Path, folder: &Path) -> Result<Option<PathBuf>, String> {
    if !is_strictly_inside(root, folder) {
        return Ok(None);
    }
    let backup_root = root.join(".rvc-sources");
    fs::create_dir_all(&backup_root)
        .map_err(|error| format!("Не удалось сохранить исходную папку модели: {error}"))?;
    let original_name = folder
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "rvc-source".into());
    let mut attempt = 0u32;
    loop {
        let sequence = NEXT_STAGING.fetch_add(1, Ordering::Relaxed);
        let backup = backup_root.join(format!(
            "{original_name}-{}-{sequence}-{attempt}",
            std::process::id()
        ));
        if fs::symlink_metadata(&backup).is_ok() {
            attempt += 1;
            continue;
        }
        fs::rename(folder, &backup)
            .map_err(|error| format!("Не удалось освободить папку для новой модели: {error}"))?;
        return Ok(Some(backup));
    }
}

/// Скачивает исходную модель из каталога, преобразует её в пакет Voice Mixer
/// и устанавливает в папку моделей.
pub fn install_catalog_model(
    model: &CatalogModel,
    root: &Path,
    progress: &SharedProgress,
) -> Result<ModelManifest, String> {
    let weights = model
        .artifacts
        .iter()
        .find(|artifact| {
            artifact.kind.eq_ignore_ascii_case("weights")
                && artifact.name.to_ascii_lowercase().ends_with(".pth")
        })
        .ok_or_else(|| "В каталоге у этой модели нет исходного .pth-файла".to_string())?;
    fs::create_dir_all(root)
        .map_err(|error| format!("Не удалось создать папку моделей: {error}"))?;
    let target = root.join(&model.id);
    if fs::symlink_metadata(&target).is_ok() {
        return Err(format!("Модель «{}» уже установлена", model.name));
    }
    let downloads = root.join(ai_models::DOWNLOAD_TEMP_DIR).join(&model.id);
    fs::create_dir_all(&downloads)
        .map_err(|error| format!("Не удалось подготовить загрузку: {error}"))?;
    let weights_path = downloads.join(&weights.name);
    let staging = create_staging(root, &model.id)?;
    let result = (|| {
        set_stage(
            progress,
            format!("Скачиваем модель «{}»…", model.name),
            weights.size,
        );
        download_verified(
            &[weights.url.as_str()],
            &weights_path,
            weights.size,
            &weights.sha256,
            &weights.name,
            progress,
        )?;
        set_stage(
            progress,
            "Преобразуем модель в формат Voice Mixer (.bpk)…",
            0,
        );
        convert_checkpoint(&weights_path, &staging)?;
        ensure_shared_companions(root, progress)?;
        set_stage(progress, "Создаём описание модели…", 0);
        let name: String = model.name.trim().chars().take(80).collect();
        let version: String = model.source.tag.trim().chars().take(64).collect();
        let version = if version.is_empty() {
            "1.0.0".to_string()
        } else {
            version
        };
        let license = if model.license.spdx.trim().is_empty() {
            model.license.name.trim().to_string()
        } else {
            model.license.spdx.trim().to_string()
        };
        ai_models::write_model_manifest(
            &staging,
            ENGINE_MAOLAN_RVC,
            &model.id,
            &name,
            &version,
            &license,
            &model.source.release_url,
            &["generator.bpk", "generator.json"],
        )?;
        finalize_install(&staging, &target, root)
    })();
    let _ = fs::remove_dir_all(&downloads);
    let _ = fs::remove_dir_all(root.join(ai_models::DOWNLOAD_TEMP_DIR));
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

/// Преобразует исходную RVC-модель (*.pth) из выбранной папки или отдельного
/// файла в установленный пакет Voice Mixer.
pub fn install_raw_rvc_folder(
    path: &Path,
    root: &Path,
    progress: &SharedProgress,
) -> Result<ModelManifest, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("Не удалось открыть выбранный путь: {error}"))?;
    if metadata.file_type().is_symlink() {
        return Err("Символические ссылки при импорте модели не поддерживаются".into());
    }
    let (checkpoint, source_dir, raw_name) = if metadata.is_file() {
        let is_checkpoint = path
            .file_name()
            .map(|name| {
                name.to_string_lossy()
                    .to_ascii_lowercase()
                    .ends_with(".pth")
            })
            .unwrap_or(false);
        if !is_checkpoint {
            return Err("Для импорта выберите исходный файл модели (.pth) или папку с ним".into());
        }
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let name = path
            .file_stem()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "rvc-model".into());
        (path.to_path_buf(), parent, name)
    } else if metadata.is_dir() {
        let checkpoint = ai_models::find_raw_rvc_checkpoint(path)
            .ok_or_else(|| "В выбранной папке не найден исходный файл модели (.pth)".to_string())?;
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| {
                checkpoint
                    .file_stem()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "rvc-model".into())
            });
        (checkpoint, path.to_path_buf(), name)
    } else {
        return Err("Выбранный путь не является файлом модели или папкой".into());
    };
    let base_id = ai_models::make_model_id(&raw_name);
    fs::create_dir_all(root)
        .map_err(|error| format!("Не удалось создать папку моделей: {error}"))?;
    let id = unique_raw_model_id(root, &base_id, &source_dir);
    let target = root.join(&id);
    if fs::symlink_metadata(&target).is_ok() && !same_directory(&target, &source_dir) {
        return Err(format!("Модель {id} уже установлена"));
    }
    let staging = create_staging(root, &id)?;
    let result = (|| {
        set_stage(
            progress,
            "Преобразуем модель в формат Voice Mixer (.bpk)…",
            0,
        );
        convert_checkpoint(&checkpoint, &staging)?;
        ensure_shared_companions(root, progress)?;
        set_stage(progress, "Создаём описание модели…", 0);
        let name: String = raw_name.trim().chars().take(80).collect();
        ai_models::write_model_manifest(
            &staging,
            ENGINE_MAOLAN_RVC,
            &id,
            &name,
            "1.0.0",
            "не указана",
            "local",
            &["generator.bpk", "generator.json"],
        )?;
        let backup = hide_original_inside_root(root, &source_dir)?;
        match finalize_install(&staging, &target, root) {
            Ok(manifest) => Ok(manifest),
            Err(error) => {
                if let Some(backup) = backup {
                    let _ = fs::rename(&backup, &source_dir);
                }
                Err(error)
            }
        }
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires VOICE_MIXER_RVC_CONVERT_SOURCE and VOICE_MIXER_RVC_CONVERT_ROOT"]
    fn installs_raw_checkpoint_with_downloaded_companions() {
        let Ok(source) = std::env::var("VOICE_MIXER_RVC_CONVERT_SOURCE") else {
            return;
        };
        let Ok(root) = std::env::var("VOICE_MIXER_RVC_CONVERT_ROOT") else {
            return;
        };
        let progress = SharedProgress::default();
        let manifest = install_raw_rvc_folder(Path::new(&source), Path::new(&root), &progress)
            .expect("convert and install raw RVC checkpoint");
        assert_eq!(manifest.engine, ENGINE_MAOLAN_RVC);
        assert!(Path::new(&root)
            .join(&manifest.id)
            .join("generator.bpk")
            .is_file());
        assert!(Path::new(&root)
            .join(".rvc-shared")
            .join(ai_models::SHARED_HUBERT_FILE)
            .is_file());
        eprintln!("installed model id={} name={}", manifest.id, manifest.name);
    }

    #[test]
    #[ignore = "requires VOICE_MIXER_RVC_CATALOG_ID and VOICE_MIXER_RVC_CONVERT_ROOT"]
    fn installs_catalog_model_with_shared_companions() {
        let Ok(id) = std::env::var("VOICE_MIXER_RVC_CATALOG_ID") else {
            return;
        };
        let Ok(root) = std::env::var("VOICE_MIXER_RVC_CONVERT_ROOT") else {
            return;
        };
        let catalog = ai_models::fetch_verified_catalog().expect("fetch verified catalog");
        let model = catalog
            .into_iter()
            .find(|model| model.id == id)
            .expect("catalog model");
        let progress = SharedProgress::default();
        let manifest = install_catalog_model(&model, Path::new(&root), &progress)
            .expect("download, convert and install catalog model");
        assert_eq!(manifest.engine, ENGINE_MAOLAN_RVC);
        assert_eq!(manifest.id, id);
        eprintln!("installed catalog model id={}", manifest.id);
    }

    fn sample_zip64_archive() -> Vec<u8> {
        let mut archive = b"0123456789".to_vec();
        archive.extend_from_slice(b"PK\x01\x02");
        let directory_offset = 10u32;
        let directory_size = 4u32;
        let zip64_position = 14u64;
        archive.extend_from_slice(b"PK\x06\x06");
        archive.extend_from_slice(&44u64.to_le_bytes());
        archive.extend_from_slice(&45u16.to_le_bytes());
        archive.extend_from_slice(&45u16.to_le_bytes());
        archive.extend_from_slice(&0u32.to_le_bytes());
        archive.extend_from_slice(&0u32.to_le_bytes());
        archive.extend_from_slice(&1u64.to_le_bytes());
        archive.extend_from_slice(&1u64.to_le_bytes());
        archive.extend_from_slice(&u64::from(directory_size).to_le_bytes());
        archive.extend_from_slice(&u64::from(directory_offset).to_le_bytes());
        archive.extend_from_slice(b"PK\x06\x07");
        archive.extend_from_slice(&0u32.to_le_bytes());
        archive.extend_from_slice(&zip64_position.to_le_bytes());
        archive.extend_from_slice(&1u32.to_le_bytes());
        archive.extend_from_slice(b"PK\x05\x06");
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive.extend_from_slice(&1u16.to_le_bytes());
        archive.extend_from_slice(&1u16.to_le_bytes());
        archive.extend_from_slice(&directory_size.to_le_bytes());
        archive.extend_from_slice(&directory_offset.to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive
    }

    fn scratch_directory() -> PathBuf {
        let unique = format!(
            "voice-mixer-zip-test-{}-{}",
            std::process::id(),
            NEXT_STAGING.fetch_add(1, Ordering::Relaxed)
        );
        let directory = std::env::temp_dir().join(unique);
        fs::create_dir_all(&directory).expect("create scratch directory");
        directory
    }

    #[test]
    fn normalizes_zip64_footer_for_conversion() {
        let staging = scratch_directory();
        let source = staging.join("model.pth");
        let archive = sample_zip64_archive();
        assert_eq!(archive.len(), 10 + 4 + 56 + 20 + 22);
        fs::write(&source, &archive).expect("write sample archive");
        let normalized = normalized_zip_checkpoint(&source, &staging)
            .expect("normalize checkpoint")
            .expect("zip64 tail normalized");
        let bytes = fs::read(&normalized).expect("read normalized archive");
        let eocd_position = archive.len() - 22;
        let expected = [&archive[..14], &archive[eocd_position..]].concat();
        assert_eq!(bytes, expected);
        assert_eq!(bytes.len(), 14 + 22);
        let _ = fs::remove_dir_all(&staging);
    }

    #[test]
    fn leaves_regular_zip_untouched() {
        let staging = scratch_directory();
        let source = staging.join("model.pth");
        let archive = sample_zip64_archive();
        // Без ZIP64-хвоста: только данные, центральный каталог и EOCD.
        let plain = [&archive[..14], &archive[archive.len() - 22..]].concat();
        fs::write(&source, &plain).expect("write plain zip");
        let normalized = normalized_zip_checkpoint(&source, &staging).expect("check plain zip");
        assert!(normalized.is_none());
        let _ = fs::remove_dir_all(&staging);
    }

    #[test]
    fn leaves_archives_that_need_zip64_untouched() {
        let staging = scratch_directory();
        let source = staging.join("model.pth");
        let mut archive = sample_zip64_archive();
        let eocd_position = archive.len() - 22;
        archive[eocd_position + 12..eocd_position + 16].copy_from_slice(&u32::MAX.to_le_bytes());
        fs::write(&source, &archive).expect("write oversized zip");
        let normalized = normalized_zip_checkpoint(&source, &staging).expect("check oversized zip");
        assert!(normalized.is_none());
        let _ = fs::remove_dir_all(&staging);
    }
}
