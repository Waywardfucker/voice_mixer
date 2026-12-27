# Каталог ИИ-моделей Voice Mixer

Voice Mixer преобразует микрофонный звук локально через движок RVC на Windows и Linux. Используется Vulkan, а при недоступности или ошибке инициализации — CPU. Это отдельный от обычных эффектов режим. Обработка идёт в фоне по секундным аудиоблокам и добавляет заметную задержку. Голос не отправляется на сервер.

В репозитории есть верифицированный каталог исходных RVC-моделей с GitHub. Автоматическая синхронизация раз в сутки получает из GitHub API актуальный релиз, автора, лицензию, commit и SHA-256 файлов. В каталог попадают только репозитории из проверяемого списка `models/registry.json`.

Исходные `.pth` из каталога устанавливаются в один шаг: кнопка «Установить и включить» скачивает веса из релиза автора, проверяет SHA-256, сама преобразует модель в `maolan-rvc-v1`, скачивает общие HuBERT и RMVPE и включает ИИ-голос. Дополнительный `.index` движок пока не использует, поэтому приложение его не скачивает. Проверка целостности не подтверждает авторство или права на голос: лицензию и правила использования нужно соблюдать самостоятельно.

<!-- catalog:start -->

Этот блок обновляется [GitHub Actions](https://github.com/Waywardfucker/voice_mixer/actions/workflows/sync-model-catalog.yml) из `models/registry.json` и GitHub API. Веса остаются в релизах их авторов.

Проверка каталога подтверждает публичный статус репозитория, стабильный релиз, закреплённый commit, заявленную лицензию и SHA-256 файлов, которые сообщает GitHub. Она не является юридической проверкой прав на исходный голос.

| Модель | Авторы и публикатор | Лицензия весов | Версия | Совместимость |
| --- | --- | --- | --- | --- |
| [Zakuro · RVC v2 (40 kHz)](https://github.com/IMUKI666/zakuro-rvc-v2/releases/tag/v1.0.1) | [@IMUKI666](https://github.com/IMUKI666) | `MIT` | `v1.0.1` | Автоматическая конвертация в `.bpk` |
| [Xiaoqi · RVC v2 (40 kHz)](https://github.com/bydsmg/xiaoqi-rvc-model/releases/tag/v1.0.0) | [@bydsmg](https://github.com/bydsmg), 来点电子盐 | `CC-BY-NC-SA-4.0` | `v1.0.0` | Автоматическая конвертация в `.bpk` |
| [Yangyang · RVC v3 (48 kHz)](https://github.com/IRIS-SCI/yangyang-rvc/releases/tag/v1.0.0) | [@IRIS-SCI](https://github.com/IRIS-SCI) | `CC-BY-NC-4.0` | `v1.0.0` | Автоматическая конвертация в `.bpk` |

### Карточки моделей

#### Zakuro · RVC v2 (40 kHz)

Японский голос Такашимы Дзакуро для RVC v2, 40 kHz, один говорящий.

- Автор репозитория: [@IMUKI666](https://github.com/IMUKI666) (repository_publisher, model_publisher).
- Участник: [RVC-Project / Retrieval-based-Voice-Conversion-WebUI](https://github.com/RVC-Project/Retrieval-based-Voice-Conversion-WebUI) (rvc_engine).
- Лицензия: [MIT License](https://github.com/IMUKI666/zakuro-rvc-v2/blob/3d02ad12d33fdc968eb713533757bb831740705f/LICENSE) (`MIT`), файл-источник: `LICENSE`.
- Исходник: [IMUKI666/zakuro-rvc-v2](https://github.com/IMUKI666/zakuro-rvc-v2), релиз [v1.0.1](https://github.com/IMUKI666/zakuro-rvc-v2/releases/tag/v1.0.1), commit `3d02ad12d33fdc968eb713533757bb831740705f`.
- Формат и совместимость: RVC v2 (.pth). **Автоматическая конвертация в `.bpk`**.

| Файл | Тип | Размер | SHA-256 |
| --- | --- | ---: | --- |
| [`zakuro-v2-40k.pth`](https://github.com/IMUKI666/zakuro-rvc-v2/releases/download/v1.0.1/zakuro-v2-40k.pth) | `weights` | 52.7 МиБ | `9d0983dd269fd9b1ec23d5514c41902562837f1154393ecfed9b7333cbced88d` |

#### Xiaoqi · RVC v2 (40 kHz)

Китайский женский голос Сяоци для RVC v2, 40 kHz, с дополнительным индексом поиска.

- Автор репозитория: [@bydsmg](https://github.com/bydsmg) (repository_publisher).
- Участник: 来点电子盐 (model_author).
- Лицензия: [Creative Commons Attribution-NonCommercial-ShareAlike 4.0](https://github.com/bydsmg/xiaoqi-rvc-model/blob/a82a6908570febe07ab74bc9079df2ebd1683656/LICENSE) (`CC-BY-NC-SA-4.0`), файл-источник: `LICENSE`.
- Исходник: [bydsmg/xiaoqi-rvc-model](https://github.com/bydsmg/xiaoqi-rvc-model), релиз [v1.0.0](https://github.com/bydsmg/xiaoqi-rvc-model/releases/tag/v1.0.0), commit `a82a6908570febe07ab74bc9079df2ebd1683656`.
- Формат и совместимость: RVC v2 (.pth + .index). **Автоматическая конвертация в `.bpk`**.

| Файл | Тип | Размер | SHA-256 |
| --- | --- | ---: | --- |
| [`xiaoqi.pth`](https://github.com/bydsmg/xiaoqi-rvc-model/releases/download/v1.0.0/xiaoqi.pth) | `weights` | 52.7 МиБ | `ae3db19d250a81ea3cec93db15970375c22480455e2efbf0d3e59cacb88a7b7b` |
| [`added_IVF2051_Flat_nprobe_1_xiaoqi_v2.index`](https://github.com/bydsmg/xiaoqi-rvc-model/releases/download/v1.0.0/added_IVF2051_Flat_nprobe_1_xiaoqi_v2.index) | `index` | 241.1 МиБ | `0c9040fa5fd49a66ad4751247cca05aa9ccfddece932b7248d9c03a1479c72fc` |

#### Yangyang · RVC v3 (48 kHz)

Фанатская RVC-модель голоса Янъян из Wuthering Waves, 48 kHz, версия v3.

- Автор репозитория: [@IRIS-SCI](https://github.com/IRIS-SCI) (repository_publisher, model_publisher).
- Участник: [库洛游戏 (Kuro Games)](https://www.kurogames.com) (character_rights_holder).
- Лицензия: [Creative Commons Attribution-NonCommercial 4.0](https://github.com/IRIS-SCI/yangyang-rvc/blob/f8dabc26f8b382bf21bf3b15de0614156e7d1a9d/README.md) (`CC-BY-NC-4.0`), файл-источник: `README.md`.
- Исходник: [IRIS-SCI/yangyang-rvc](https://github.com/IRIS-SCI/yangyang-rvc), релиз [v1.0.0](https://github.com/IRIS-SCI/yangyang-rvc/releases/tag/v1.0.0), commit `f8dabc26f8b382bf21bf3b15de0614156e7d1a9d`.
- Формат и совместимость: RVC v2 architecture (.pth + .index), 48 kHz. **Автоматическая конвертация в `.bpk`**.

| Файл | Тип | Размер | SHA-256 |
| --- | --- | ---: | --- |
| [`yangyang_v3_48k.pth`](https://github.com/IRIS-SCI/yangyang-rvc/releases/download/v1.0.0/yangyang_v3_48k.pth) | `weights` | 54.9 МиБ | `1ef5450bcc71adc1d0773e13897365e8dbe9344b03c21405c421b4402335ca48` |
| [`yangyang_v3_48k.index`](https://github.com/IRIS-SCI/yangyang-rvc/releases/download/v1.0.0/yangyang_v3_48k.index) | `index` | 44.0 МиБ | `61aaccde03c03d54e1ca7ba5b8921d13c5a5b795906c357a490843fb8a99f773` |

Модели с пометкой «Автоматическая конвертация» можно установить прямо из каталога в приложении: кнопка «Установить и включить» скачает веса из релиза автора, проверит SHA-256, преобразует их в формат Voice Mixer и сразу включит ИИ-голос. Веса не копируются в репозиторий Voice Mixer.

<!-- catalog:end -->

## Как включить голос за пару действий

1. Откройте «Голоса» → вкладку «ИИ-модели».
2. В блоке «Верифицированные модели с GitHub» нажмите **«Установить и включить»** у выбранного голоса.
3. Дождитесь окончания загрузки и преобразования. Модель появится в списке установленных, пресет с рекомендованными настройками создастся сам, ИИ-преобразование включится автоматически.

Первый запуск скачивает общие файлы HuBERT (~361 МиБ) и RMVPE (~345 МиБ) один раз в `<папка моделей>/.rvc-shared`. Следующие модели используют их повторно. Файлы движка имеют закреплённые размеры и SHA-256 и берутся из официальных репозиториев [HuBERT](https://huggingface.co/maolandaw/HuBERT) и [RMVPE](https://huggingface.co/maolandaw/RMVPE) с резервным зеркалом. Ознакомьтесь с лицензиями этих репозиториев.

Если модель уже лежит на компьютере, перетащите в окно папку с исходным `.pth` (или сам файл). Приложение найдёт чекпойнт, преобразует его и включит голос. Папки с исходными файлами, которые уже находятся внутри каталога моделей, приложение находит при проверке и показывает кнопку **«Преобразовать и включить»**. Чтобы переключиться между установленными голосами, достаточно нажать на название модели. Для каждого голоса можно создать и сохранить собственные пресеты высоты тона, выравнивания громкости и ID говорящего.

## Формат пакета

Установленная модель содержит `model.json`, `generator.bpk` и `generator.json`. В `model.json` все файлы, кроме самого описания, перечислены с точным размером и SHA-256:

```text
my-voice/
├── model.json
├── generator.bpk
└── generator.json
```

`generator.bpk` — преобразователь RVC v2, а `generator.json` — его конфигурация из конвертации. Совместимые `hubert_v2.bpk` и `rmvpe.bpk` можно положить внутрь конкретной модели (тогда они должны быть перечислены в её `model.json`) либо один раз в `<папка моделей>/.rvc-shared`. Приоритет у файлов внутри папки модели.

Для ручной конвертации собственного совместимого чекпойнта можно использовать Maolan Vocal 0.0.6. Установите его CLI отдельно и запустите из папки с исходным `.pth`:

```sh
cargo install maolan-vocal --version 0.0.6
maolan-vocal convert-rvc --input my-voice.pth --output generator.bpk --version v2 --f0 true
```

`generator.json` создаёт команда конвертации. При установке из приложения общие HuBERT и RMVPE скачиваются автоматически.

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
    { "path": "generator.json", "size": 123, "sha256": "64 шестнадцатеричных символа" }
  ]
}
```

Замените демонстрационные размеры и хеши фактическими значениями. Хеши считаются так:

```sh
sha256sum generator.bpk generator.json
```

Перенесите в manifest размеры из `stat -c %s имя_файла`. Не запускайте скрипты из архива модели. Для установки откройте «Голоса» → «ИИ-модели» → «Выбрать папку модели…». Если у пакета нет своих HuBERT и RMVPE, положите их в `.rvc-shared` внутри папки моделей. После установки голос включится автоматически.

Подготовить `model.json` из папки с файлами пакета можно вспомогательной командой из корня исходного репозитория:

```sh
python3 models/create_manifest.py ./my-voice \
  --id my-voice \
  --name "My Voice" \
  --version 1.0.0 \
  --license "укажите лицензию весов" \
  --source https://github.com/author/model/releases/tag/v1.0.0
```

Скрипт только считает размеры и контрольные суммы и создаёт описание пакета. Voice Mixer не запускает его или любые другие скрипты из папки модели.

На Windows и Linux предпочтительно используется Vulkan backend, а при его недоступности — CPU. CUDA не требуется. Обработка может идти медленнее воспроизведения на слабых процессорах или без аппаратного Vulkan. Входящий звук ждёт в очереди до 30 секунд; при переполнении отбрасываются самые старые блоки, а преобразованный звук продолжает приходить с увеличенной задержкой. Если модель не загрузилась или обработка завершилась ошибкой, микрофон временно звучит без ИИ. Первая загрузка модели и запуск движка займут дополнительное время.

ONNX-пакеты старого формата можно проверять и хранить, но ИИ-инференс для них не подключён. Для преобразования голоса используется формат `maolan-rvc-v1`.

Исходные папки с `.pth`, которые находились внутри каталога моделей и были преобразованы на месте, сохраняются в скрытой служебной папке `.rvc-sources`. При желании их можно удалить вручную.

## Безопасность и лицензии

Устанавливаются только перечисленные файлы из папки пакета. Пути обхода каталога, символические ссылки и исполняемые скрипты не принимаются. Установка проверяет целостность файла, а выбор модели и согласие с её лицензией остаются ответственностью пользователя. Не включайте в каталог модели, если разрешение на распространение веса и голоса не подтверждено.
