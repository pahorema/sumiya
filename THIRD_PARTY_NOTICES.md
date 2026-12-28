# Third-party notices

Sumiya's own code is under the [MIT licence](LICENSE). It stands on free software by others. The licence texts of every crate compiled into the program are in `licenses/CRATES.txt`, inside the
archive of each release (`cargo xtask licences FILE` regenerates it). Everything else is here.

## In the program

- [Rune](https://github.com/anomalyco/rune), © 2026 Anomaly, [MIT](docs/licenses/Rune-MIT.txt). Draws the interface.
- [Inter](https://rsms.me/inter/), © The Inter Project Authors, [SIL OFL 1.1](docs/licenses/Inter-OFL.txt).
- [SQLite](https://sqlite.org/copyright.html), public domain.
- On Android, the certificate verifier of [rustls-platform-verifier 0.7.1](https://github.com/rustls/rustls-platform-verifier), © its authors,
  [MIT](docs/licenses/rustls-platform-verifier-MIT.txt) or Apache 2.0, in `crates/android/java/org/rustls` with one change marked there, and the Kotlin standard library, Apache 2.0.
- On Android, the classes extensions expect, taken from [Suwayomi-Server 2.4.2373](https://github.com/Suwayomi/Suwayomi-Server/tree/9f8cc818b5df6d0e7e10e0de415903635d2c04de) and
  converted, otherwise unmodified: its own, [MPL 2.0](docs/licenses/Suwayomi-MPL.txt); kotlinx, OkHttp, Okio, RxJava and AndroidX, Apache 2.0; jsoup, Brotli, Injekt and natural-comparator, MIT.
- The icon is the work of Sumiya's author.

## Optional parts

Installed from **Settings → Components**, from the addresses of whoever publishes them and with their SHA-256 digest fixed in the
program. The full archive already contains those marked ●.

| Part | Project | Licence |
| --- | --- | --- |
| Java ● | [Eclipse Temurin 21](https://github.com/adoptium/temurin21-binaries), reduced with jlink on Windows, as published on Linux | GPL-2.0 with Classpath Exception, notices in `runtime/jre/legal` |
| Extension compatibility ● | [Suwayomi-Server 2.4.2373](https://github.com/Suwayomi/Suwayomi-Server/tree/9f8cc818b5df6d0e7e10e0de415903635d2c04de), unmodified, with AndroidCompat, Kotlin, OkHttp and dex2jar | [MPL 2.0](docs/licenses/Suwayomi-MPL.txt) and the licences of its components |
| Package verification ● | [Android apksig](https://android.googlesource.com/platform/tools/apksig/) | Apache 2.0 |
| DirectML ● | [ONNX Runtime](https://github.com/microsoft/onnxruntime) and [DirectML 1.15.4](https://www.nuget.org/packages/Microsoft.AI.DirectML/1.15.4) | MIT, Microsoft terms |
| ONNX Runtime and WebGPU, on Linux ● | [ONNX Runtime 1.31.1](https://github.com/microsoft/onnxruntime) and its [WebGPU EP 0.6.0](https://pypi.org/project/onnxruntime-ep-webgpu/), with [Dawn](https://dawn.googlesource.com/dawn) inside | MIT, BSD-3-Clause |
| ONNX Runtime and WebGPU, on Android | [ONNX Runtime 1.32.0 for Android](https://repo.maven.apache.org/maven2/com/microsoft/onnxruntime/onnxruntime-android/1.32.0/), with [Dawn](https://dawn.googlesource.com/dawn) inside | MIT, BSD-3-Clause |
| TensorRT for RTX ● | [TensorRT-RTX EP 0.5.1](https://github.com/NVIDIA/TensorRT-RTX-EP-ABI) | Apache 2.0, NVIDIA terms |
| CUDA and cuDNN | [ONNX Runtime CUDA EP](https://github.com/microsoft/onnxruntime/releases/tag/plugin-ep-cuda/v0.4.0), cuBLAS, NVRTC, cuDNN | MIT, CUDA EULA, cuDNN SLA |
| Page models | [MangaJaNai and IllustrationJaNai](https://github.com/the-database/MangaJaNai/releases) by the-database | [CC BY-NC 4.0](https://creativecommons.org/licenses/by-nc/4.0/), non-commercial use only |
| Text recognition | PP-OCRv6 and PP-OCRv5 by PaddlePaddle, manga variants by Kellenok, balloon detector by ogkalu | Apache 2.0 |
| Translation | Hy-MT by Tencent, manga variant by fumetodev | Apache 2.0 |
| Panels and cleaning | manga-panel-rfdetr by forkger, lama-manga by ogkalu | Apache 2.0 |
| Japanese dictionary | [JMdict and KANJIDIC2](https://www.edrdg.org/edrdg/licence.html) by the Electronic Dictionary Research and Development Group, through [jmdict-simplified](https://github.com/scriptin/jmdict-simplified) | CC BY-SA 4.0 |

Extensions are chosen and installed by whoever uses Sumiya, under their own licences. [Keiyoushi](https://github.com/keiyoushi/extensions),
[Mihon](https://github.com/mihonapp/mihon) and [MangaJaNaiCLI](https://github.com/the-database/MangaJaNaiConverterGui) were technical
references: none of their source code is in this repository.

## Example pictures

Pages from [Pepper&Carrot](https://www.peppercarrot.com) by David Revoy and contributors,
[CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), resized, enhanced and with two balloons lettered in Japanese.
