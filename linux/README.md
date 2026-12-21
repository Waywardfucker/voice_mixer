# Voice Mixer для Linux

Linux-версия использует PipeWire для захвата звука отдельных процессов, а CPAL — для микрофона и вывода микса. Микшер, Soundpad, голосовые эффекты, профили, темы и статистика используют общий код приложения.

Пока Linux-версию нужно собирать из исходников. Автообновление Windows `.exe` отключено. Новые версии можно скачать со страницы релизов или собрать самостоятельно.

## Требования

Нужна графическая сессия с PipeWire, WirePlumber и совместимым PulseAudio-сервером PipeWire. Выбранное приложение должно передавать PipeWire свой PID и имя исполняемого файла. У приложений Flatpak и браузеров с отдельными аудиопроцессами эти метаданные могут отличаться, поэтому захват может не найти их аудиоузел.

Для сборки на Debian или Ubuntu установите зависимости и утилиты PipeWire:

```sh
sudo apt update
sudo apt install build-essential pkg-config libclang-dev libasound2-dev libasound2-plugins libpipewire-0.3-dev libgtk-3-dev libx11-dev libxrandr-dev libxi-dev libxcursor-dev libxinerama-dev libwayland-dev libxkbcommon-dev libgl1-mesa-dev libxdo-dev pipewire-bin pipewire-pulse wireplumber pulseaudio-utils
```

Установите стабильный Rust через [rustup](https://rustup.rs/), затем соберите проект из корневой папки репозитория:

```sh
bash linux/build.sh
```

Готовый файл появится в `target/release/voice-mixer`. Скрипт запускает `cargo build --release --locked`.

## Настройка звука

1. Запустите PipeWire и WirePlumber в графической сессии.
2. Создайте виртуальное устройство вывода. Для PulseAudio-совместимого сервера PipeWire выполните:

   ```sh
   pactl load-module module-null-sink sink_name=voice_mixer sink_properties=device.description=VoiceMixer rate=48000 channels=2
   ```

3. Добавьте псевдоним ALSA в `~/.asoundrc`, чтобы CPAL мог выбрать виртуальный выход по имени:

   ```text
   pcm.voice_mixer {
       type pulse
       device "voice_mixer"
   }
   ctl.voice_mixer {
       type pulse
       device "voice_mixer"
   }
   ```

   Перезапустите Voice Mixer и выберите `voice_mixer` как устройство вывода.
4. В Discord, OBS или другом приложении выберите `Monitor of VoiceMixer` как микрофон. Не включайте отдельное прослушивание микса, если оно создаёт обратную связь.
5. Добавьте приложение в настройках микшера по имени Linux-процесса, например `firefox`, `vlc` или `spotify`. Удалите Windows-имена с окончанием `.exe` из старого конфига. Процесс должен быть запущен и воспроизводить звук, чтобы PipeWire показал аудиопоток.

PipeWire подключает захват к выходному узлу выбранного процесса. Обычный вывод приложения на колонки при этом остаётся без изменений. Если процесс запущен, но захват не начинается, проверьте имя исполняемого файла и наличие `application.process.id` и `application.process.binary` в выводе `pw-dump`.

Для микрофона и вывода микса используется CPAL. Список устройств зависит от аудиосервера, псевдонимов ALSA и прав пользователя. Выберите псевдоним виртуального выхода для микса и настоящий микрофон для входа.

## Файлы пользователя

Конфигурация и профили хранятся в `${XDG_CONFIG_HOME:-$HOME/.config}/VoiceMixer/`. Автозапуск использует `${XDG_CONFIG_HOME:-$HOME/.config}/autostart/voice-mixer.desktop`. Статистика и данные Soundpad также находятся в папке настроек пользователя.

В папке `linux/` находятся инструкции и скрипт сборки. Модули Rust остаются общими с Windows-версией, а захват звука и системные функции выбираются для платформы при сборке.
