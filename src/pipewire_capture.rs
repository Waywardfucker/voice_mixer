//! Захват выхода отдельного приложения из аудиографа PipeWire.

use crate::engine::{Resampler, Source};
use pipewire as pw;
use pw::spa;
use spa::param::format::{MediaSubtype, MediaType};
use spa::param::format_utils;
use spa::pod::Pod;
use std::collections::HashMap;
use std::io::Cursor;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::sync::Once;
use std::time::Duration;

static PIPEWIRE_INIT: Once = Once::new();

struct CaptureData {
    format: spa::param::audio::AudioInfoRaw,
    source: Arc<Source>,
    output_rate: u32,
    resampler: Option<Resampler>,
    converted: Vec<f32>,
    output: Vec<f32>,
}

/// Ищет активный PipeWire-узел вывода, принадлежащий PID приложения.
pub(crate) fn node_for_app(pid: u32, executable: &str) -> Result<Option<u32>, String> {
    let output = Command::new("pw-dump")
        .output()
        .map_err(|e| format!("не удалось запустить pw-dump ({e}). Установите PipeWire tools"))?;
    if !output.status.success() {
        return Err("pw-dump завершился с ошибкой".into());
    }
    let objects: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("не удалось прочитать список PipeWire ({e})"))?;
    if !objects.is_array() {
        return Err("pw-dump вернул неожиданный формат".into());
    }

    Ok(find_node_for_app(&objects, pid, executable))
}

/// Захватывает узел приложения и переводит стереосэмплы на частоту микшера.
pub(crate) fn run(
    pid: u32,
    executable: &str,
    output_rate: u32,
    source: Arc<Source>,
    stop: Arc<AtomicBool>,
) -> Result<(), String> {
    PIPEWIRE_INIT.call_once(pw::init);
    let node = node_for_app(pid, executable)?
        .ok_or_else(|| format!("аудиопоток {} (PID {pid}) не найден в PipeWire", executable))?;

    let mainloop = pw::main_loop::MainLoopBox::new(None).map_err(|e| e.to_string())?;
    let context =
        pw::context::ContextBox::new(mainloop.loop_(), None).map_err(|e| e.to_string())?;
    let core = context.connect(None).map_err(|e| e.to_string())?;
    let props = pw::properties::properties! {
        *pw::keys::MEDIA_TYPE => "Audio",
        *pw::keys::MEDIA_CATEGORY => "Capture",
        *pw::keys::MEDIA_ROLE => "Music",
        *pw::keys::APP_NAME => "Voice Mixer",
        *pw::keys::NODE_NAME => format!("voice-mixer-capture-{pid}"),
    };
    let stream = pw::stream::StreamBox::new(&core, "Voice Mixer application capture", props)
        .map_err(|e| e.to_string())?;

    let user_data = CaptureData {
        format: Default::default(),
        source: source.clone(),
        output_rate,
        resampler: None,
        converted: Vec::with_capacity(output_rate as usize / 10 * 2),
        output: Vec::with_capacity(output_rate as usize / 10 * 2),
    };
    let _listener = stream
        .add_local_listener_with_user_data(user_data)
        .param_changed(|_, data, id, param| {
            let Some(param) = param else { return };
            if id != spa::param::ParamType::Format.as_raw() {
                return;
            }
            let Ok((media_type, media_subtype)) = format_utils::parse_format(param) else {
                return;
            };
            if media_type != MediaType::Audio || media_subtype != MediaSubtype::Raw {
                return;
            }
            if data.format.parse(param).is_ok() {
                data.resampler = Some(Resampler::new(data.format.rate(), data.output_rate));
            }
        })
        .process(|stream, data| {
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let buffers = buffer.datas_mut();
            let Some(buffer_data) = buffers.first_mut() else {
                return;
            };
            let (offset, size) = {
                let chunk = buffer_data.chunk();
                (chunk.offset() as usize, chunk.size() as usize)
            };
            let Some(bytes) = buffer_data.data() else {
                return;
            };
            let start = offset.min(bytes.len());
            let end = start.saturating_add(size).min(bytes.len());
            let Some(raw) = bytes.get(start..end) else {
                return;
            };
            let channels = data.format.channels().max(1) as usize;
            let samples = raw.chunks_exact(4);
            let frames = samples.len() / channels;
            if frames == 0 {
                return;
            }
            data.converted.clear();
            for frame in raw.chunks_exact(channels * 4) {
                let left = f32::from_le_bytes(frame[0..4].try_into().unwrap());
                let right = if channels > 1 {
                    f32::from_le_bytes(frame[4..8].try_into().unwrap())
                } else {
                    left
                };
                data.converted.push(left);
                data.converted.push(right);
            }
            if let Some(resampler) = data.resampler.as_mut() {
                data.output.clear();
                resampler.process(&data.converted, &mut data.output);
                data.source.push(&data.output);
            } else {
                data.source.push(&data.converted);
            }
        })
        .register()
        .map_err(|e| e.to_string())?;

    let mut audio_info = spa::param::audio::AudioInfoRaw::new();
    audio_info.set_format(spa::param::audio::AudioFormat::F32LE);
    let object = spa::pod::Object {
        type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
        id: spa::param::ParamType::EnumFormat.as_raw(),
        properties: audio_info.into(),
    };
    let encoded = spa::pod::serialize::PodSerializer::serialize(
        Cursor::new(Vec::new()),
        &spa::pod::Value::Object(object),
    )
    .map_err(|e| e.to_string())?
    .0
    .into_inner();
    let mut params = [Pod::from_bytes(&encoded)
        .ok_or_else(|| "PipeWire не смог прочитать формат аудиопотока".to_string())?];
    stream
        .connect(
            spa::utils::Direction::Input,
            Some(node),
            pw::stream::StreamFlags::AUTOCONNECT
                | pw::stream::StreamFlags::MAP_BUFFERS
                | pw::stream::StreamFlags::RT_PROCESS,
            &mut params,
        )
        .map_err(|e| e.to_string())?;

    *source.status.lock().unwrap() = format!("захват PipeWire (PID {pid})");
    while !stop.load(Relaxed) {
        mainloop
            .loop_()
            .iterate(pw::loop_::Timeout::Finite(Duration::from_millis(100)));
    }
    let _ = stream.disconnect();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn matches_playback_node_by_pid_or_executable_name() {
        let objects: serde_json::Value = serde_json::from_str(
            r#"[
                {"id": 10, "info": {"props": {"media.class": "Stream/Output/Audio", "application.process.id": "123", "application.process.binary": "firefox"}}},
                {"id": 11, "info": {"props": {"media.class": "Audio/Source", "application.process.id": "123"}}},
                {"id": 12, "info": {"props": {"media.class": "Stream/Output/Audio", "application.process.id": "456", "application.process.binary": "vlc"}}}
            ]"#,
        )
        .unwrap();
        assert_eq!(find_node_for_app(&objects, 123, "firefox"), Some(10));
        assert_eq!(find_node_for_app(&objects, 456, "vlc"), Some(12));
        assert_eq!(find_node_for_app(&objects, 789, "vlc"), Some(12));
        assert_eq!(find_node_for_app(&objects, 789, "unknown"), None);
    }

    #[test]
    fn matches_playback_node_using_its_pipewire_client_properties() {
        let objects: serde_json::Value = serde_json::from_str(
            r#"[
                {"id": 48, "type": "PipeWire:Interface:Client", "info": {"props": {
                    "application.process.id": 812,
                    "application.process.binary": "pw-cat"
                }}},
                {"id": 49, "type": "PipeWire:Interface:Node", "info": {"props": {
                    "media.class": "Stream/Output/Audio",
                    "client.id": 48
                }}}
            ]"#,
        )
        .unwrap();

        assert_eq!(find_node_for_app(&objects, 812, "pw-play"), Some(49));
    }

    #[test]
    #[ignore = "requires an active PipeWire session and pw-play"]
    fn captures_live_pipewire_audio_into_the_source_buffer() {
        let mut player = Command::new("pw-play")
            .args([
                "--raw",
                "--rate",
                "48000",
                "--channels",
                "2",
                "--format",
                "f32",
                "--target",
                "auto_null",
                "/dev/zero",
            ])
            .spawn()
            .expect("pw-play must be installed");
        let pid = player.id();
        thread::sleep(Duration::from_millis(250));

        if !matches!(node_for_app(pid, "pw-play"), Ok(Some(_))) {
            let _ = player.kill();
            let _ = player.wait();
            panic!("pw-dump did not show the test playback node for PID {pid}");
        }

        let source = Source::new();
        let stop = Arc::new(AtomicBool::new(false));
        let capture_source = source.clone();
        let capture_stop = stop.clone();
        let capture = thread::spawn(move || {
            run(pid, "pw-play", 48_000, capture_source, capture_stop)
        });
        thread::sleep(Duration::from_secs(1));
        stop.store(true, Relaxed);
        let capture_result = capture.join().expect("capture thread should not panic");
        let _ = player.kill();
        let _ = player.wait();

        assert!(capture_result.is_ok(), "{capture_result:?}");
        assert!(
            source.buffered_sample_count() > 0,
            "no samples reached the mixer source"
        );
    }
}

fn find_node_for_app(objects: &serde_json::Value, pid: u32, executable: &str) -> Option<u32> {
    let objects = objects.as_array()?;
    let props_by_id: HashMap<u64, &serde_json::Value> = objects
        .iter()
        .filter_map(|object| {
            let id = object.get("id")?.as_u64()?;
            let props = object.get("info")?.get("props")?;
            Some((id, props))
        })
        .collect();

    objects.iter().find_map(|object| {
        let info = object.get("info")?;
        let props = info.get("props")?;
        if props.get("media.class")?.as_str()? != "Stream/Output/Audio" {
            return None;
        }
        let client_props = props
            .get("client.id")
            .and_then(pipewire_id)
            .and_then(|client_id| props_by_id.get(&client_id).copied());
        let process_id = props
            .get("application.process.id")
            .or_else(|| client_props.and_then(|client| client.get("application.process.id")));
        let matches_pid = process_id.and_then(pipewire_id) == Some(pid as u64);
        let binary = props
            .get("application.process.binary")
            .or_else(|| client_props.and_then(|client| client.get("application.process.binary")));
        let matches_name = binary
            .and_then(serde_json::Value::as_str)
            .is_some_and(|binary| {
                let binary = std::path::Path::new(binary)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or(binary);
                let expected = std::path::Path::new(executable)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or(executable);
                binary.eq_ignore_ascii_case(expected)
            });
        (matches_pid || matches_name)
            .then(|| object.get("id")?.as_u64()?.try_into().ok())
            .flatten()
    })
}

fn pipewire_id(value: &serde_json::Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str()?.parse::<u64>().ok())
}
