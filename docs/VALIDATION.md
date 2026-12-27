# 验证记录 / Validation

## 2026-12-22 · 帧对齐 / Frame alignment

- 在 48 kHz、1664 kb/s 的 E-AC-3 JOC Flat 7.1 实际样本中，两个载荷均省略 codec data，包含一个不透明 warp-3 元素。按 Player 兼容规则校验后，9,613 个单元均可独立起播。选取 206.452 至 307.616 秒，实际起点为 206.432 秒，提前 960 采样。输出 101.184 秒，3,162 个音频包与从原轨第 6,451 个包（从零开始）起的内容逐包一致。OpenJOC 从新起点冷启动解出全部包，每包均取得 15 个对象映射。此项不验证起始波形与连续解码逐采样一致。
- 旧输出的 MP4 同步表只标第一包。对它选取同一区间，规划拒绝回退到零，并报告将提前 206.452 秒。合成测试同时覆盖正常跨包回退、首包内取整、零点起播、精确模式预卷，以及 GUI 队列和 CLI 提示。
- 合成样本 `seek-binding-change.ec3` 验证了完整与宽松绑定不能混用。单独打开后半段可取得六个安全起点。未确认的元数据偏移仍采用保守规则。

## 2026-12-17 · macOS ARM64 · v0.1.0

Rust 1.98.0，GPAC 26.02.0，FFmpeg / FFprobe 8.0.1，MediaInfo 26.01。

| 检查 | 结果 |
|---|---|
| AC-4 A-JOC 连续解码 | 从 48 kHz 音轨选取 [240001, 480001)。以首个源访问单元开始解码，Core 输出的 240000 个采样 × 21 路对象及 LFE 共 20160000 字节，与连续解码对应区间逐字节相同。FFprobe 报告起点 0、时长 240000。播放器的真实媒体随机访问测试通过 |
| AC-4 中途起播对照 | 同样的选区从第 97 个访问单元（序号从零开始，呈现时间 4.096 秒）复制。载荷和时间正确，播放器能起播，部分对象 PCM 与连续解码有差异。精确模式因此保留源轨开头。这个样本的前置音频为 242049 个采样，含原始 2048 个 priming 采样 |
| 合成 AC-4 | 10 个 AC41 帧，4 个完整随机访问点，3392 采样 priming。测试覆盖精确二次裁切、单采样、同步表与码流冲突、原始 CRC、裸流往返及大于 4 GiB 的虚拟偏移。另用 Core 比较移动对象的 9000 个采样，完全一致 |
| 合成 E-AC-3 JOC | OpenJOC 从独立片段冷启动解码，与源轨的连续对象、LFE、位置、增益、继承矩阵和 2048 采样跨帧渐变对照。两段分别从第 2 和第 91 个访问单元起解。另测偏移为 1312 采样的 Flat 7.1 保守回退 |
| JOC 识别 | FFprobe 和 MP4Box 识别合成访问单元的 JOC 信令。MediaInfo 26.01 对该合成 I0+D0 向量只报告 Dolby Digital Plus。在实际编码的 JOC 样本上，三者均能识别 Atmos。标签识别与对象连续性分别检查 |
| 容器和标签 | 多轨 MP4 按 ID 提取第 2 轨，FFprobe 读回标题、艺术家、语言和 handler 名。另用合成标签检查封面和轨道名保留、章节相关字段和旧 gapless 信息过滤 |
| AC-4 连续性与 MP4 回读 | 删除完整帧或中途改变对象数后，索引拒绝输入。保留合法的序号回绕。篡改输出的 `co64`、`stsc`、`stts`、`mvhd`、`tkhd` 或移除必要的 `stss` 后，`verify` 均拒绝输出 |
| E-AC-3 配置 | `seek-history.ec3` 整轨峰值为 139 kb/s，首包单独封装为 138 kb/s。合成 96→384 kb/s 变码率流写入 384 kb/s。检查 1 至 6 声道的四种服务类型共 24 组，视障、听障辅助音频分别写入 `bsmod` 2、3 |
| FFmpeg 末包 | 直接编码 32、44.1、48 kHz 各 0.205、1、1.5 秒的 E-AC-3 MP4。9 组均通过整轨精确裁切、裸流提取及末采样裁切。FFprobe 读回精确输出的呈现时长与源轨索引一致 |
| 失败路径 | 预卷上限、损坏 CRC、截断、非法索引、非本地轨道、加密、分片、缺失配置提供者、写满、取消、输入与目标同名或硬链接别名、禁止覆盖均有测试 |
| 跨平台 | Windows x64、Linux x64 的 Rust 全目标交叉检查通过。另在 Linux ARM64 容器完成 GPAC 和 C 桥构建与动态链接检查。Windows x64 和 Linux x64 本机运行留给 CI，未在本轮执行 |

以上只覆盖列出的样本、工具和平台。没有验证所有硬件、播放器或裸流配置。时间线检查不会替代独立的音频解码对照。

The local AC-4 comparison matched all 20,160,000 PCM bytes when decoding from the original start. A shorter prefix starting at a later random access point did not reproduce the same object PCM. OpenJOC tests compare cold-start object and LFE output with a continuous reference and compare the timed metadata updates that control position and gain. Third-party presentation and passthrough support remain device-dependent.

## 复跑 / Reproduction

在源码目录运行。真实输入留在本机。Core 解码器和播放器测试程序由各自项目单独构建，均为可选参数。下列示例采用标准 Cargo 目标目录。

```sh
cargo test --workspace --locked --release
cargo build --locked --release
python3 -B scripts/runtime.py --release
python3 -B scripts/smoke.py target/release/macincut
python3 -B scripts/check_interop.py target/release/macincut
python3 -B scripts/check_interop.py target/release/macincut \
  --core /path/to/macinac4 --ac4 /path/to/ajoc.m4a \
  --joc /path/to/joc.m4a --player-tests /path/to/player-test-binary
```

`smoke.py` 仅需 CLI 与随附的动态库。`check_interop.py` 使用 FFmpeg、FFprobe、MP4Box、MediaInfo。`--ac4` 需要 48 kHz、至少 11.1 秒且有多个中途随机访问点的 A-JOC 文件。`--joc` 需要至少 1.25 秒的 48 kHz JOC 内容。长文件只截取从头开始的连续前段作参照，临时音频在检查后自动清理。

## 原码流拼接验证 / Packet joins

2026-12-17 在 macOS ARM64 上，用独立工具预先制作 48 kHz 的 437.5 Hz 和 875 Hz 合成测试音。每个输入的可见时长为 98304 个采样。分别取 A 的 [0, 49152) 和 B 的 [49152, 98304)，在同一种编码内拼接。测试工具与 MacinCut 分开运行。

| 输入 | 按物理包序号核对输出，序号从 0 开始 | 播放时长 |
|---|---|---|
| AC-4 A-JOC 448 kb/s | A [0, 25) 与 B [25, 49)，49 包逐字节相同。保留开头 2048 个预卷采样 | 98304 个采样 |
| E-AC-3 JOC 768 kb/s | A [0, 33) 与 B [33, 66)，66 包逐字节相同。前后各保留 1536 个采样 | 98304 个采样 |

单独用 MacinDecode Core 和 OpenJOC 解码，在两段内部依次测得 437.5 Hz 和 875 Hz。OpenJOC 的 ADM 导出包含额外的尾部音频，呈现时长按 MP4 编辑列表核对。此测试不保证任意两个文件都能拼接，也不证明接缝处没有听感差异。

以下检查接受预先准备好的同时间线、同包网格、不同载荷的两条 MP4 音轨。脚本调用 FFprobe 读取物理包位置，逐包对比并交叉核对 SHA-256，不生成输入素材。

```sh
python3 -B scripts/check_concat.py target/release/macincut a-ac4.m4a b-ac4.m4a \
  --split-sample 49152 --split-packet 25 --output-packets 49
python3 -B scripts/check_concat.py target/release/macincut a-ec3.m4a b-ec3.m4a \
  --split-sample 49152 --split-packet 33 --output-packets 66
```
