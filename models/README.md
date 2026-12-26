# Каталог ИИ-моделей Voice Mixer

На Linux Voice Mixer преобразует микрофонный звук локально через движок RVC. Используется Vulkan, а при недоступности или ошибке инициализации — CPU. Это отдельный от обычных эффектов режим. Обработка идёт в фоне по секундным аудиоблокам и добавляет заметную задержку. Голос не отправляется на сервер.

В репозитории есть верифицированный каталог исходных RVC-моделей с GitHub. Автоматическая синхронизация раз в сутки получает из GitHub API актуальный релиз, автора, лицензию, commit и SHA-256 файлов. В каталог попадают только репозитории из проверяемого списка `models/registry.json`.

Исходные `.pth` и `.index` из каталога не являются готовым пакетом Voice Mixer. Их можно скачать у автора и вручную преобразовать в `maolan-rvc-v1`, как описано ниже. Приложение проверяет размеры файлов и SHA-256 из `model.json`, но эта проверка сама по себе не подтверждает авторство или права на голос.

<!-- catalog:start -->

Этот блок обновляется [GitHub Actions](https://github.com/Waywardfucker/voice_mixer/actions/workflows/sync-model-catalog.yml) из `models/registry.json` и GitHub API. Веса остаются в релизах их авторов.

Проверка каталога подтверждает публичный статус репозитория, стабильный релиз, закреплённый commit, заявленную лицензию и SHA-256 файлов, которые сообщает GitHub. Она не является юридической проверкой прав на исходный голос.

| Модель | Авторы и публикатор | Лицензия весов | Версия | Совместимость |
| --- | --- | --- | --- | --- |
| [柘榴 · RVC v2 (40 kHz)](https://github.com/IMUKI666/zakuro-rvc-v2/releases/tag/v1.0.1) | [@IMUKI666](https://github.com/IMUKI666) | `MIT` | `v1.0.1` | Нужна конвертация в `.bpk` |
| [七 (Xiaoqi) · RVC v2 (40 kHz)](https://github.com/bydsmg/xiaoqi-rvc-model/releases/tag/v1.0.0) | [@bydsmg](https://github.com/bydsmg), 来点电子盐 | `CC-BY-NC-SA-4.0` | `v1.0.0` | Нужна конвертация в `.bpk` |
| [秧秧 (Yangyang) · RVC v3 (48 kHz)](https://github.com/IRIS-SCI/yangyang-rvc/releases/tag/v1.0.0) | [@IRIS-SCI](https://github.com/IRIS-SCI) | `CC-BY-NC-4.0` | `v1.0.0` | Нужна конвертация в `.bpk` |

### Карточки моделей

#### 柘榴 · RVC v2 (40 kHz)

Японский голос Такашимы Дзакуро для RVC v2, 40 kHz, один говорящий.

- Автор репозитория: [@IMUKI666](https://github.com/IMUKI666) (repository_publisher, model_publisher).
- Участник: [RVC-Project / Retrieval-based-Voice-Conversion-WebUI](https://github.com/RVC-Project/Retrieval-based-Voice-Conversion-WebUI) (rvc_engine).
- Лицензия: [MIT License](https://github.com/IMUKI666/zakuro-rvc-v2/blob/3d02ad12d33fdc968eb713533757bb831740705f/LICENSE) (`MIT`), файл-источник: `LICENSE`.
- Исходник: [IMUKI666/zakuro-rvc-v2](https://github.com/IMUKI666/zakuro-rvc-v2), релиз [v1.0.1](https://github.com/IMUKI666/zakuro-rvc-v2/releases/tag/v1.0.1), commit `3d02ad12d33fdc968eb713533757bb831740705f`.
- Формат и совместимость: RVC v2 (.pth). **Нужна конвертация в `.bpk`**.

| Файл | Тип | Размер | SHA-256 |
| --- | --- | ---: | --- |
| [`zakuro-v2-40k.pth`](https://github.com/IMUKI666/zakuro-rvc-v2/releases/download/v1.0.1/zakuro-v2-40k.pth) | `weights` | 52.7 МиБ | `9d0983dd269fd9b1ec23d5514c41902562837f1154393ecfed9b7333cbced88d` |

#### 七 (Xiaoqi) · RVC v2 (40 kHz)

Китайский женский голос Сяоци для RVC v2, 40 kHz, с дополнительным индексом поиска.

- Автор репозитория: [@bydsmg](https://github.com/bydsmg) (repository_publisher).
- Участник: 来点电子盐 (model_author).
- Лицензия: [Creative Commons Attribution-NonCommercial-ShareAlike 4.0](https://github.com/bydsmg/xiaoqi-rvc-model/blob/a82a6908570febe07ab74bc9079df2ebd1683656/LICENSE) (`CC-BY-NC-SA-4.0`), файл-источник: `LICENSE`.
- Исходник: [bydsmg/xiaoqi-rvc-model](https://github.com/bydsmg/xiaoqi-rvc-model), релиз [v1.0.0](https://github.com/bydsmg/xiaoqi-rvc-model/releases/tag/v1.0.0), commit `a82a6908570febe07ab74bc9079df2ebd1683656`.
- Формат и совместимость: RVC v2 (.pth + .index). **Нужна конвертация в `.bpk`**.

| Файл | Тип | Размер | SHA-256 |
| --- | --- | ---: | --- |
| [`xiaoqi.pth`](https://github.com/bydsmg/xiaoqi-rvc-model/releases/download/v1.0.0/xiaoqi.pth) | `weights` | 52.7 МиБ | `ae3db19d250a81ea3cec93db15970375c22480455e2efbf0d3e59cacb88a7b7b` |
| [`added_IVF2051_Flat_nprobe_1_xiaoqi_v2.index`](https://github.com/bydsmg/xiaoqi-rvc-model/releases/download/v1.0.0/added_IVF2051_Flat_nprobe_1_xiaoqi_v2.index) | `index` | 241.1 МиБ | `0c9040fa5fd49a66ad4751247cca05aa9ccfddece932b7248d9c03a1479c72fc` |

#### 秧秧 (Yangyang) · RVC v3 (48 kHz)

Фанатская RVC-модель голоса Янъян из Wuthering Waves, 48 kHz, версия v3.

- Автор репозитория: [@IRIS-SCI](https://github.com/IRIS-SCI) (repository_publisher, model_publisher).
- Участник: [库洛游戏 (Kuro Games)](https://www.kurogames.com) (character_rights_holder).
- Лицензия: [Creative Commons Attribution-NonCommercial 4.0](https://github.com/IRIS-SCI/yangyang-rvc/blob/f8dabc26f8b382bf21bf3b15de0614156e7d1a9d/README.md) (`CC-BY-NC-4.0`), файл-источник: `README.md`.
- Исходник: [IRIS-SCI/yangyang-rvc](https://github.com/IRIS-SCI/yangyang-rvc), релиз [v1.0.0](https://github.com/IRIS-SCI/yangyang-rvc/releases/tag/v1.0.0), commit `f8dabc26f8b382bf21bf3b15de0614156e7d1a9d`.
- Формат и совместимость: RVC v2 architecture (.pth + .index), 48 kHz. **Нужна конвертация в `.bpk`**.

| Файл | Тип | Размер | SHA-256 |
| --- | --- | ---: | --- |
| [`yangyang_v3_48k.pth`](https://github.com/IRIS-SCI/yangyang-rvc/releases/download/v1.0.0/yangyang_v3_48k.pth) | `weights` | 54.9 МиБ | `1ef5450bcc71adc1d0773e13897365e8dbe9344b03c21405c421b4402335ca48` |
| [`yangyang_v3_48k.index`](https://github.com/IRIS-SCI/yangyang-rvc/releases/download/v1.0.0/yangyang_v3_48k.index) | `index` | 44.0 МиБ | `61aaccde03c03d54e1ca7ba5b8921d13c5a5b795906c357a490843fb8a99f773` |

Для моделей с пометкой «Нужна конвертация» скачайте веса только с указанной страницы релиза и соберите пакет `maolan-rvc-v1` по инструкции выше. Автоматическая загрузка исходных `.pth` в Voice Mixer не выполняется, потому что они не являются готовым пакетом приложения.

<!-- catalog:end -->

## Поддерживаемый пакет для Linux

Установщик принимает папку с файлами ниже. Все файлы, кроме `model.json`, должны быть перечислены в его массиве `files` с точным размером и SHA-256.

```text
my-voice/
├── model.json
├── generator.bpk
├── generator.json
├── hubert_v2.bpk
└── rmvpe.bpk
```

`generator.bpk` — преобразователь RVC v2, а `generator.json` — его конфигурация из конвертации. `hubert_v2.bpk` и `rmvpe.bpk` — совместимые вспомогательные модели. Используйте один и тот же проверенный набор версий, который поддерживает поставщик модели.

Для конвертации собственного совместимого чекпойнта можно использовать Maolan Vocal 0.0.6. Установите его CLI отдельно и запустите из папки с исходным `.pth`:

```sh
cargo install maolan-vocal --version 0.0.6
maolan-vocal convert-rvc --input my-voice.pth --output generator.bpk --version v2 --f0 true
```

Подготовьте `hubert_v2.bpk` и `rmvpe.bpk` из совместимых наборов [HuBERT](https://huggingface.co/maolandaw/HuBERT) и [RMVPE](https://huggingface.co/maolandaw/RMVPE), затем прочитайте лицензию и условия использования каждого репозитория. Не распространяйте файлы, если права неясны. `generator.json` создаёт команда конвертации.

Пример `model.json`:

```json
{
  "format_version": 1,
  "engine": "maolan-rvc-v1",
  "id": "sample-voice",
  "name": "Sample Voice",
  "version": "1.0.0",
  "license": "укажите точную лицензию весов",
  "source": "https://github.com/author/model-release",
  "files": [
    { "path": "generator.bpk", "size": 123, "sha256": "64 шестнадцатеричных символа" },
    { "path": "generator.json", "size": 123, "sha256": "64 шестнадцатеричных символа" },
    { "path": "hubert_v2.bpk", "size": 123, "sha256": "64 шестнадцатеричных символа" },
    { "path": "rmvpe.bpk", "size": 123, "sha256": "64 шестнадцатеричных символа" }
  ]
}
```

Замените демонстрационные размеры и хеши фактическими значениями. Хеши считаются так:

```sh
sha256sum generator.bpk generator.json hubert_v2.bpk rmvpe.bpk
```

Перенесите в manifest размеры из `stat -c %s имя_файла`. Не запускайте скрипты из архива модели. Для установки откройте «Голоса» → «ИИ-модели» → «Выбрать папку модели…». После проверки выберите установленную модель, сохраните пресет и включите ИИ-преобразование.

Подготовить `model.json` из папки с четырьмя файлами можно вспомогательной командой из корня исходного репозитория:

```sh
python3 models/create_manifest.py ./my-voice \
  --id my-voice \
  --name "My Voice" \
  --version 1.0.0 \
  --license "укажите лицензию весов" \
  --source https://github.com/author/model/releases/tag/v1.0.0
```

Скрипт только считает размеры и контрольные суммы и создаёт описание пакета. Voice Mixer не запускает его или любые другие скрипты из папки модели.

На Linux предпочтительно используется Vulkan backend, а при его недоступности — CPU. CUDA не требуется. Обработка может идти медленнее воспроизведения на слабых процессорах или без аппаратного Vulkan. Входящий звук ждёт в очереди до 30 секунд; при переполнении отбрасываются самые старые блоки, а преобразованный звук продолжает приходить с увеличенной задержкой. Если модель не загрузилась или обработка завершилась ошибкой, микрофон временно звучит без ИИ. Первая загрузка модели и запуск движка займут дополнительное время.

## Windows

Установленные ONNX-пакеты старого формата можно проверять и хранить. AI-инференс для них пока не подключён. Linux-пакет `maolan-rvc-v1` предназначен для Linux.

## Безопасность и лицензии

Устанавливаются только перечисленные файлы из папки пакета. Пути обхода каталога, символические ссылки и исполняемые скрипты не принимаются. Установка проверяет целостность файла, а выбор модели и согласие с её лицензией остаются ответственностью пользователя. Не включайте в каталог модели, если разрешение на распространение веса и голоса не подтверждено.
