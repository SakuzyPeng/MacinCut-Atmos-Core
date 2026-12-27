# Third-party notices and GPAC replacement

Original MacinCut code and the synthetic AC-4 example (`examples/moving.mp4` in the CLI ZIP) use the [MIT license](LICENSE). The core also contains code from OpenJOC under [Apache-2.0](licenses/OpenJOC-Apache-2.0.txt). The `macincut-core` manifest records both licenses as `MIT AND Apache-2.0`. The source workspace pins the AC-4 and OpenJOC dependencies in Cargo.lock. Each CLI package includes RUST-LICENSES.txt with dependency versions and their license texts.

- [MacinDecode-AC4-Core](https://github.com/SakuzyPeng/MacinDecode-AC4-Core/tree/21c6b3b56dcb098f4b48ac8f752326087d8ad324) provides MIT-licensed bitstream and ISO BMFF readers. The CLI needs no generated decoding tables.
- [OpenJOC fork](https://github.com/SakuzyPeng/OpenJOC/tree/0b94c5e5e9e053edc4097e75f0deb4861bdae36d) provides E-AC-3, EMDF, JOC and OAMD parsing and binding under Apache-2.0. The binding classifier in `crates/macincut-core/src/binding.rs` is an extracted subset of the upstream API. The separate warp-3 compatibility rule and tests follow MacinDecode Spatial Player's vendor/openjoc-api at d878f1b. The synthetic JOC controls derive from OpenJOC admission vectors via MacinDecode Spatial Player. See the fixture notes in the source tree. No HRTF databases are bundled.
- The native build recipe adapts the MIT-licensed MacinDecode Spatial Player build recipe at 9f06967. The GPAC code is unmodified. The bridge is part of MacinCut.

## Local desktop builds

The desktop app uses eframe, egui and wgpu. Its Warm Paper controls and OpenJOC dither sequence are adapted from MacinDecode Spatial Player (MIT, SakuzyPeng). Waveform analysis uses OpenJOC and optionally MacinDecode AC-4 Core. System fonts are loaded at runtime. The locally built macOS app places GPAC's license in `Contents/Resources/GPAC-COPYING` and its replaceable libraries in `Contents/MacOS/macincut-runtime`. After replacing those libraries, re-sign the bundle locally. The local app build is separate from the CLI distribution archive.

## GPAC 26.02.0

The raw-to-MP4 configuration provider uses a separate, replaceable GPAC shared library under LGPL 2.1 or later. Its license is in `macincut-runtime/COPYING`. The binary ZIP contains the exact [upstream source archive](https://codeload.github.com/gpac/gpac/tar.gz/refs/tags/v26.02.0), CMake recipe, bridge and build script under `source/`. SHA-256 of the archive is `7a265e1cd58b317d8c9175816a54e0ab14199c21d81eb779047d7088fca52ae4`.

To rebuild from an extracted ZIP, use Python 3.12+, CMake 3.21+ and Apple Clang on macOS, Visual Studio x64 on Windows, or GCC on Linux. From the directory containing the executable run

```sh
python3 -B source/scripts/runtime.py --archive source/gpac-v26.02.0.tar.gz --dest replacement
```

To use modified GPAC sources, unpack the tarball separately, apply your changes and build the recipe with `cmake -S source/native -B build -DGPAC_ROOT=/absolute/path/to/gpac-26.02.0 -DCMAKE_BUILD_TYPE=Release`. On Windows append `-A x64`. Run `cmake --build build --config Release` and `cmake --install build --config Release --prefix replacement`.

Close the application and replace `libgpac` in `macincut-runtime` with the ABI-compatible build. If the bridge is rebuilt, replace `macincut_config` as well. Use the platform extension `.dylib`, `.dll` or `.so`. On macOS, ad hoc sign replacement libraries with `codesign --force --sign - --timestamp=none FILE`. Runtime compatibility is checked by ABI, without a binary digest lock. Only install libraries you trust.

## 中文说明

MacinCut 原创代码和 CLI 压缩包中的合成 AC-4 示例采用 MIT 许可。核心库还包含采用 Apache-2.0 许可的 OpenJOC 绑定判断代码。各合成测试素材的来源及许可见源码中的 `crates/macincut-core/tests/fixtures/README.md`。

裸流导入 MP4 使用可单独替换的 GPAC 动态库。发行包内含许可证、固定版本的原始压缩源码、桥接源码和构建脚本。在解压目录运行上面的 Python 命令即可重新构建。关闭程序后，用兼容版本替换 `macincut-runtime` 内的 `libgpac` 和需要更新的 `macincut_config`。macOS 上替换后需重新签名。其余裁切路径无需加载动态库。
