# Voice Mixer

**Соберите микрофон, звук программ и Soundpad в один виртуальный микрофон.**

[![Последний стабильный релиз](https://img.shields.io/github/v/release/Waywardfucker/voice_mixer?style=flat-square&color=8b68ff)](https://github.com/Waywardfucker/voice_mixer/releases/latest)
![Windows and Linux](https://img.shields.io/badge/platform-Windows%2010%2F11%20%7C%20Linux-58d3b4?style=flat-square)
![MIT License](https://img.shields.io/badge/license-MIT-657286?style=flat-square)

**Скачать** · [Windows](https://github.com/Waywardfucker/voice_mixer/releases/latest/download/voice-mixer.exe) · [Linux x86_64](https://github.com/Waywardfucker/voice_mixer/releases/latest/download/voice-mixer-linux-x86_64.tar.gz) · [все файлы и SHA-256](https://github.com/Waywardfucker/voice_mixer/releases/latest)

[Сайт проекта](https://waywardfucker.github.io/voice_mixer/) · [Каталог ИИ-моделей](models/README.md) · [Руководство по Linux](linux/README.md) · [Техническое руководство](docs/technical-guide.md) · [Видео на YouTube](https://www.youtube.com/@VOICEMIXER)

**Перед загрузкой:** для запуска нужен вход через GitHub. Приложение отправляет счётчик запусков, использование основных функций и ограниченные коды ошибок, привязанные к GitHub-аккаунту. Аудио, имена файлов и тексты ошибок не отправляются. [Что собирается и как используются данные](PRIVACY.md).

![Окно Voice Mixer с управлением уровнями микрофона, приложений, Soundpad и виртуального выхода](site/assets/mixer-screen.png)

## Что делает программа

Voice Mixer складывает несколько звуковых источников в один поток. Вы отправляете его в Discord, OBS, Zoom или игру как звук микрофона.

Можно добавить свой микрофон, браузер, музыку, игры и звуковые эффекты. Уровень каждого источника меняется отдельно. В программу также встроены шумоподавление, голосовые эффекты и Soundpad.

## Что понадобится

- **Windows 10/11.** Для виртуального микрофона установите [VB-CABLE](https://vb-audio.com/Cable/). Поддерживается Windows 10 версии 2004 или новее.
- **Linux x86_64.** Нужна графическая среда с PipeWire. Установка и настройка описаны в [руководстве для Linux](linux/README.md).
- **Discord, OBS, игра или другая программа**, куда вы хотите передать готовый микс.

## Первый запуск в Windows

1. Установите VB-CABLE и скачайте [`voice-mixer.exe`](https://github.com/Waywardfucker/voice_mixer/releases/latest/download/voice-mixer.exe). Установщик не нужен.
2. Откройте Voice Mixer. В **Настройки → Выход** выберите `CABLE Input`.
3. Во вкладке **Микрофон** добавьте свой микрофон. Во вкладке **Микшер** добавьте программы по имени процесса, например `chrome.exe` или `spotify.exe`.
4. В Discord, OBS или игре выберите `CABLE Output` как устройство микрофона.

Готово. Для проверки включите индикатор уровня в Voice Mixer и произнесите пару слов.

## Первый запуск в Linux

1. Скачайте Linux-архив из [последнего релиза](https://github.com/Waywardfucker/voice_mixer/releases/latest) и проверьте его по приложенному файлу SHA-256.
2. Установите зависимости и настройте виртуальный выход по [инструкции для Linux](linux/README.md).
3. Запустите приложение. Добавьте микрофон и приложение, которое уже воспроизводит звук.
4. В Discord, OBS или другой программе выберите монитор виртуального выхода как микрофон.

На Linux обновления устанавливаются вручную. Инструкция содержит команды для распаковки новой версии.

## Если не слышно звук

- Проверьте, что Voice Mixer отправляет звук в виртуальный кабель.
- Проверьте, что приложение для звонков или записи использует выход этого же кабеля как микрофон.
- Убедитесь, что нужный источник добавлен и не выключен.
- Для Linux следуйте разделу проверки PipeWire в [руководстве](linux/README.md).

## Основные возможности

- Отдельная громкость микрофона, приложений и звуков Soundpad.
- Шумоподавление, фильтры и эквалайзер для микрофона.
- Голосовые эффекты и горячие клавиши.
- Локальные RVC-модели на Linux, отдельные папка и пресеты, импорт перетаскиванием и синхронизируемый каталог моделей с GitHub.
- Настраиваемые профили и темы оформления.
- Локальные настройки. Программа не сохраняет запись микрофона.

## Ссылки

- [Сайт проекта с QR-кодами](https://waywardfucker.github.io/voice_mixer/)
- [YouTube-канал Voice Mixer](https://www.youtube.com/@VOICEMIXER)
- [Верифицированный каталог ИИ-моделей и инструкция по формату пакетов](models/README.md)
- [Исходный код и релизы](https://github.com/Waywardfucker/voice_mixer)
- [Поддержать разработку через DonateX](https://donatex.gg/donate/waywardfucker)
- [Написать автору в Telegram](https://t.me/waywardFK). Там публикуются редко, это дополнительный способ связи.

## Хотите разобраться глубже?

В [техническом руководстве](docs/technical-guide.md) описаны путь аудиосигнала на Windows и Linux, конфигурация, горячие клавиши, сборка, тесты и ограничения.

## Лицензия

Voice Mixer распространяется по лицензии [MIT](LICENSE).
