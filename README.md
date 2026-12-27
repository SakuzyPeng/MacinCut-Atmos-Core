# MacinCut-Atmos-Core

简体中文 · [English](README.en.md)

MacinCut 可以裁切、换封装和拼接 AC-4、E-AC-3 及 Dolby Digital Plus JOC 音轨，全程复制压缩音频包，不重新编码。对象轨迹、增益、混音矩阵、EMDF、动态范围控制和未知扩展随音频包保留。每个文件输出一条音轨。

[下载命令行工具](https://github.com/SakuzyPeng/MacinCut-Atmos-Core/releases/latest) · [从源码运行桌面应用](#从源码运行) · [拼接音轨](#原码流拼接) · [集成 Rust 库](#开发与集成)

**分享前先看复制范围。** 精确模式按 MP4 编辑列表播放指定区间，文件中可能保留从源轨开头到入点的全部音频。任何人都能提取这段隐藏音频。物理模式会向外取整，也可能包含选区之外的内容。MP4 裁切还可能带上原文件的标题、艺术家和封面。

## 用示例试切

选择 macOS Apple Silicon、Windows x64 或 Linux x64 的 CLI 压缩包，解压后在其中打开终端。以下命令使用随包提供的合成 AC-4 测试音。Windows 下把 `./macincut` 换成 `.\macincut.exe`。

```sh
./macincut cut examples/moving.mp4 -o clip.m4a --start 0.05 --end 0.25 --dry-run
./macincut cut examples/moving.mp4 -o clip.m4a --start 0.05 --end 0.25
./macincut inspect clip.m4a
```

第一条只预览。比较 `Presentation` 和 `Copied` 两行，可以看到 0.2 秒的片段用了多少选区外音频。第二条写入并校验，第三条应显示 9600 个采样。使用源码时，示例位于 `crates/macincut-core/tests/fixtures/moving.mp4`。

## 桌面应用

把文件拖入窗口，或按 ⌘O / Ctrl+O 多选。每行任务单独保存一份文件。初始选中整轨，多音轨文件可在右上角选轨。点击「从此文件再切一段」可共用同一份音轨索引和波形。

- 在整轨上拖出选区。拖动两端调整边界，拖动中间平移片段，Shift 拖动重新框选。滚轮围绕指针缩放。浅绿色标出同一文件的其他片段。
- 起止时间与时长支持秒、`MM:SS.sss`、`HH:MM:SS.sss` 和精确的 `#采样序号`，按 Enter 提交。左下角可按时间同步到不同采样率的音轨。
- 选择 M4A、MP4 或原编码的裸流。扩展名随格式变化。队列中的估算只计压缩载荷。「技术详情」给出实际复制与播放范围。每项回读校验通过后才保存，取消后保留已完成的文件。同批重名任务会报错，覆盖选项也不能替换输入。
- 波形取自解码后的声道或对象峰值。JOC 显示 E-AC-3 基础声道，未进行空间渲染。波形不可用时仍可编辑和导出。当前版本没有试听功能，拼接使用 CLI。

### 从源码运行

```sh
cargo run --locked --release -p macincut-gui -- input.m4a
python3 -B scripts/gui.py
```

第一条直接运行，默认启用 E-AC-3 波形。第二条构建本机应用并准备裸流转 MP4 需要的 GPAC 运行库，已有运行库会复用，传入 `--rebuild-runtime` 可重建。macOS 输出本地签名的 `dist/MacinCut.app`，其他平台输出 Cargo release 目录下的 `macincut-gui`。中文使用系统字库，Linux 可安装 Noto Sans CJK。

AC-4 波形依赖 [MacinDecode AC-4 Core](https://github.com/SakuzyPeng/MacinDecode-AC4-Core/tree/21c6b3b56dcb098f4b48ac8f752326087d8ad324) 按该版本说明生成的 ETSI 规范表。使用 `--spec-dir` 或设置 `MACINDECODE_AC4_SPEC_DIR` 指向包含 `generated/` 的规范目录。直接用 Cargo 时设置该变量并添加 `--features ac4-waveform`。没有规范表时省略这两个设置，AC-4 裁切和校验仍可使用。CLI 发行包仍独立构建。

## 命令行

在发行包目录中运行 `./macincut`，Windows 使用 `.\macincut.exe`。需要把裸流装进 MP4 时，请把 `macincut-runtime` 保留在可执行文件旁边。下面的命令假设已加入 PATH。

```sh
macincut inspect input.m4a
macincut cut input.m4a -o clip.m4a --start 5 --end 10
macincut cut input.ac4 -o clip.m4a --start 00:00:05.5 --duration 30
macincut cut video.mp4 --track-id 2 -o clip.ec3 --start 5 --end 10
macincut cut input.m4a -o clip.m4a --start-sample 240001 --end-sample 480001
macincut cut input.m4a -o clip.m4a --start 5 --end 10 --dry-run --json
macincut cut input.ec3 -o clip.mp4 --start 15 --duration 10 --max-preroll 2
macincut cut input.mp4 -o aligned.m4a --mode aligned --start 5 --end 10
```

| 输出 | 缺省模式 | 行为 |
|---|---|---|
| `.mp4`、`.m4a` | `exact` | 在采样时钟上设定呈现区间。可指定 `--mode aligned` |
| `.ac4` | `aligned` | AC-4 完整同步帧 |
| `.ec3`、`.eac3` | `aligned` | E-AC-3 完整六块访问单元，保留关联子流 |

- 输入按内容识别。MP4 可含视频和其他音轨。支持的音轨超过一条时用 `--track-id` 指定 `inspect` 列出的 ID。裸流按 ID 1 处理。输入输出编码必须相同。
- 区间包含起点、不含终点。可用十进制秒、`HH:MM:SS.sss`（最多九位小数）或从 0 开始的采样序号。时间转到音频采样时钟后四舍五入。`--duration` 从已换算的起点起算。默认从头到尾，也可用于整轨换封装。裸流没有 MP4 的原始延迟信息，时间零点是第一帧开头。
- `--max-preroll` 以秒或时间码限制入点之前允许保留的音频，超出即失败。计入原有隐藏数据。`--dry-run` 仅读取和规划，未试写 GPAC 配置。`--force` 允许原子替换已有目标，始终拒绝覆盖输入和硬链接别名。
- `--json` 将 `schema_version: 1`、`kind`、`data` 写入 stdout。`inspect` 返回音轨数组、安全起点总数和前 32 个位置。`plan` 和 `cut` 报告中，`requested`、`copied`、`presentation` 均以源呈现采样为坐标，负值表示原有预卷。`duration_samples` 是实际输出时长。进度和诊断走 stderr。退出码 0 表示成功，2 表示用法或选择错误，130 表示取消，其他错误为 1。
- CLI 流式写同目录临时文件，回读输出，检查配置、标签、时间、包数、逐包内容和载荷 SHA-256，完成后才发布。Ctrl+C 会请求取消。`verified` 代表这些码流和封装检查已通过。

## 精度与边界

**精确模式**将原文件的起始空编辑、媒体起点和请求区间合并为新的 `elst`，电影时钟按采样率写入。播放器需要遵守编辑列表并解码预卷。第三方播放器、HDMI 直通或再次换封装时可能忽略这些信息。

- AC-4 的完整随机访问点能独立起播。实测 A-JOC 从中途 I 帧开始解码，部分对象 PCM 与连续解码有差异。因此本版 AC-4 精确模式保留源轨开头的解码历史。处理长曲目建议先用 `--dry-run` 查看实际保留量。
- 普通 E-AC-3 回退一个完整单元。JOC 对照初始绑定、序列、矩阵、OAMD 更新时间、渐变和偏移，寻找连续三个完整刷新单元。必要时保留更长历史或回退到源头。末尾按 QMF 延迟保留真实预读，普通路径 577 采样，Flat 7.1 或未能确认的路径按 1217 采样预留，最多到源文件末尾。
- **物理模式**从不晚于入点的最近安全位置开始，到覆盖终点的完整包结束。AC-4 检查全局 I 帧、音频、OAMD、presentation 独立性和已有的同步表。JOC 需要完整刷新。可跨多个包回退到较早的非零安全起点，队列和命令行会提示提前量。若从后续包只能退回首包或呈现时间零点，规划会报错并阻止导出。主动从零开始或在首包内取整不受影响。物理模式不写隐藏音频的编辑列表，冷启动的首段声音可能与连续解码有差异。
- 裸 AC-4 原样保留 AC40/AC41 及 CRC。转入 MP4 时移除 Annex G 外层，反向生成 AC40 同步头。哈希只覆盖内部音频包。E-AC-3 保留完整码字，包括 I0 和依赖子流。
- AC-4 逐帧检查序号与配置。支持计数器正常回绕和从零重新起算，拒绝序号断裂、对象布局或子流映射变化。裸 E-AC-3 转入 MP4 时，`dec3` 的峰值码率按实际复制的全部帧组计算，向上取整到 kb/s。音频服务类型 `bsmod` 取自独立子流。
- 部分 FFmpeg 文件在 `stts` 中缩短了 E-AC-3 末包时长。若末包完整且时长为正整数个采样，程序会提示并按完整的 1536 个采样封装。精确模式用编辑列表保留原播放终点，物理模式会包含尾部填充。单采样时间戳偏差仍按原值保留并提示。
- MP4 同类裁切保留整份样本描述、`dac4` 或 `dec3`、语言、轨道名称，以及可识别的 iTunes 静态标签，包括曲名、艺术家、专辑、封面、年份、流派、版权和曲序。原文件漏标 JOC 时保留原始配置并告警。跳过章节、歌词、旧 gapless 和未识别的标签。裸流无法承载这些容器字段。
- 支持普通、未加密、自包含、单样本描述的 MP4，允许前置空编辑和一个 1 倍速媒体编辑。要求线性音频时间、媒体时钟是采样率的整数倍、编码配置稳定。保留 AC-4 交替帧时长。极短选区必须包含音频。上限为 64 MiB 的 moov、约 16 MiB 的 AC-4 包和每轨 400 万个访问单元。索引内存随包数增长，音频逐包读取。
- 不支持解密、分片、TrueHD、APAC 或视频输出。裁切不会恢复发行码流里原本没有的母版信息，也不调整响度或生成淡变。

## 原码流拼接

`concat` 只复制完整音频包。可按顺序提供多个文件，也可以在 JSON 清单中多次引用同一文件，按源呈现时间选择区间。

```sh
macincut concat part1.ec3 part2.ec3 -o joined.ec3
macincut concat --manifest edit.json -o joined.m4a --dry-run --json
macincut concat --manifest edit.json -o joined.m4a
```

以下 `edit.json` 假设两条音轨在第 49152 个采样有连续、兼容的接点。相对路径以清单目录为准。可用 `start`、`end` 表示秒或时间码，用 `track_id` 选轨。

```json
{
  "segments": [
    {"input": "a.m4a", "end_sample": 49152},
    {"input": "b.m4a", "start_sample": 49152}
  ]
}
```

- MP4 默认用一个编辑列表保留首段预卷与末段预读。内部接点要求前段结束于包边界、后段从独立包开始。AC-4 还检查拓扑和序号，JOC 检查对象刷新、绑定与序号。独立编码的文件不一定能直接首尾相接。混合编码、不兼容的接点或时钟会报错。
- 裸流要求完整包区间。显式使用 `--aligned` 允许向外取整，可能重复或暴露选区外的声音。AC-4 首段从源轨开头复制以保留解码历史。物理输出会直接播放这部分。请先查看 `--dry-run --json` 的 `source_packets`。
- 拼接不带入各文件标签。输出 MP4 使用 GPAC 重建封装配置。`--scratch-dir` 可将临时压缩音频放在其他已挂载卷。发布前回读并核对载荷 SHA-256 和时间线。`--force` 不允许覆盖输入或清单。压缩包一致不能保证接点处的解码状态或波形连续。

## 开发与集成

Rust 2024，MSRV 1.98。构建可选动态库需要 Python 3.12+、CMake 3.21+ 和本机 C 工具链。可用 `MACINCUT_GPAC_ARCHIVE` 指定已下载的锁定源码归档。生产路径不调用 FFmpeg 或 MP4Box。

```sh
cargo build --release --locked
python3 -B scripts/runtime.py --release
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace --release
python3 -B scripts/package.py --reuse-runtime
```

`scripts/package.py` 默认也会构建动态库并在打包前运行双向换封装测试。发行包和校验文件位于 `dist/`。CI 面向 Apple Silicon、Windows x64 和 Linux x64。目录中只有源代码时，`cargo build` 可先独立完成所有无需 GPAC 的功能。

```rust
use macincut_core::{ClipRequest, Format, Time, Stop, plan, execute};
use std::io::Cursor;

fn clip(input: &[u8]) -> macincut_core::Result<Vec<u8>> {
    let mut source = Cursor::new(input); // 已含 AC-4 或 E-AC-3 的 MP4
    let mut request = ClipRequest::new(Format::Mp4);
    request.start = Time::Samples(100);
    request.stop = Stop::End(Time::Samples(200));
    let mut monitor = |_| true; // 返回 false 取消
    let job = plan(&mut source, &request, &mut monitor)?;
    let mut destination = Cursor::new(Vec::new());
    execute(&mut source, &mut destination, &job, None, &mut monitor)?;
    Ok(destination.into_inner())
}
```

`inspect` 可提前列出音轨，`verify` 可再次检查已完成的文件。保持输入句柄内容不变，文件场景传入可定位的 reader 和空白可读写临时文件。裸流转 MP4 时传入 `Some(&macincut_gpac::Gpac::bundled())`。宿主也可实现 `ConfigProvider`。自有封装器使用 `ClipPlan::mp4_sample_entry`、`visit_packets`、`media_start_ticks` 和 `leading_empty_samples`，按首包 DTS 归零并应用呈现时长。

参见 [验证记录](docs/VALIDATION.md) 和 [第三方许可与 GPAC 替换说明](THIRD_PARTY.md)。

MacinCut 是独立开发的项目。文中提及的 Dolby 产品和格式名称仅用于说明兼容性。
