# StampSort RS

[![开源协议 MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

按照片上印出的年月日、时分整理照片，生成 6 寸 JPEG 和多页 PDF。Rust 实现桌面程序、命令行、网页服务、OCR 和排版。三个 ONNX 模型合计约 730 KiB，已嵌入程序，CPU 可离线识别。

## 使用

Windows x64 可运行安装包，或完整解压绿色包后双击 stampsort.exe。请保留同目录的 DLL。原生窗口依赖 Microsoft Edge WebView2，亦可用 `stampsort gui --browser`。Linux 解压后在程序目录执行以下命令。

```sh
./stampsort gui
./stampsort sort ./照片 -o ./结果
./stampsort all ./照片.zip -o ./整理 --bleed 2.5
./stampsort print ./照片 --pdf --chunk 30 -o ./打印
./stampsort all --help
```

- 桌面端可在导出前预览、核验并手动修改时间。命令行接受多张图片、目录或 ZIP，默认生成 report.csv。
- sort 默认按年、月、日复制。all 同时生成分类副本、6 寸图和 PDF。print 默认只输出 6 寸图，增加 --no-jpg 可只生成 PDF。默认 300 DPI，JPEG 质量 95。
- 用 `--sort-dir '{年}/{月}/{日}'` 指定相对目录。--print-dir 和 --pdf-dir 也支持 {日期}、{年}、{月}、{月份}、{日}。{月份} 不补零。--name-format 可选 datetime、orig、time。
- 默认保留原文件。分类 JPEG 可写入时间标记，用 --no-mark 关闭。仅在已备份时对 sort 或 all 使用 --move，该选项会删除已成功分类的本地源照片，ZIP 保留。PDF 和报告完成后才开始移除已校验的源文件。移除阶段中断时，已移除的文件不会自动回滚。重新导出同一组 PDF 时会清理清单中未改动的旧分卷，请为不同批次选择独立目录。
- 待核验项默认只记入报告，跳过移动和打印。--copy-review 会额外复制到待核验目录。--no-ocr 关闭识别，不根据文件名、EXIF 或相邻照片推算时间。

## 界面操作

- v0.1.9 起，在「设置 → 诊断」开启调试模式，关闭设置后重试拖入或粘贴，点击窗口左下角的调试状态查看并复制记录。重新加载窗口会关闭调试模式。记录只包含本次会话的诊断信息，复制前可预览。清空面板不会删除本机日志。

- Windows 桌面版可从微信多选图片消息拖入窗口。拖入的文件会复制到本机临时目录，请预留磁盘空间。若微信只提供内部消息格式，请尝试复制图片后按 Ctrl+V，或保存后再拖入。设置中的「拖放诊断」可查看接收到的数据类型。

- 桌面照片库按 Ctrl+F 搜索文件名或日期，点击列表按钮切换浏览方式。筛选只影响浏览，导出仍覆盖整批符合条件的照片。
- 点击「核验」直接打开第一张待核验照片。预览时可滚轮缩放、拖动查看，双击切换放大和复位，左右方向键切换照片，Esc 关闭。
- 网页端可在上传前移除文件或清空选择。每页最多显示 100 项，处理全部已选项。完成后可只看待核验和失败项。

## 识别范围

自动寻找同款白色横排时间水印，例如 `2026.11.03 14:25`。横图、竖图、方图或裁切图均可尝试，时间行可在四角、边缘或画面中间。请保留完整清晰的一行日期和时间。竖排、倾斜、分行、不同颜色或小到无法分辨的文字仍可能需要手动核验。

标准 2400 × 1800 模板和宽度至少 1200 像素的同模板 4∶3 横图优先读取左下角时间行。该位置通过核验后直接返回，不再搜索其他位置。也可输入 530 × 100 时间行。固定区域无法确认或尺寸不匹配时，程序在整张图中按白色笔画、数字高度和间距定位最多四个候选区域。自动定位的结果须通过双模型和第三模型复核。搜索发现互相冲突的完整读数时进入待核验。多时间水印图片请人工确认。程序无法保证排除所有无水印照片，请单独保存存档原图。

桌面端「水印放大」显示本次识别使用的区域。导出预览和打印排版使用相同的定位结果，尽量避开时间行。时间框不包含下方的备注等其他文字，打印前请预览确认。升级后重新添加照片即可重算识别缓存，人工修正保留。

两个模型并行读取不同裁剪，每个模型输出两组结果。初读至少三组给出完整且一致的 12 位数字，例如 202611031425 对应 2026-11-03 14:25。日期须有效且年份在 1990 至 2100 之间。对 3 和 8 另查逐位置信度，证据不足时拒绝。弱结果按需换裁剪复读。模型仍可能一致误读，真实照片的准确率尚未验证达到 99.99%。

桌面端打开待核验照片时会自动放大可定位的时间行。A 和 B 为双模型初读，「复核」来自独立的 22 KiB 旧版识别模型。冲突数字标红。点击候选或用 Alt+数字填入，确认后按 Enter 保存。第三模型不会将双模型已经拒绝的结果改为自动通过。

## 性能和本地数据

- Windows 11、6 核 12 线程、16 GB 内存建议先用均衡模式，通常同时处理 4 张。节能模式处理 1 张，极速模式最多 6 张。启动任务时按可用内存下调。单张仍可并行运行两套 OCR。无需 CUDA。
- 桌面默认在配置目录的 ocr.sqlite3 保存内容哈希、尺寸、OCR 读数和人工修改，不保存原图。退出后可删除数据库及同名 -wal、-shm 文件清除记录，人工修正也会丢失。配置目录可用 STAMPSORT_CONFIG 指定。桌面导出默认按内容及最终时间去重，可在设置中关闭。
- 命令行按需启用缓存，例如 `./stampsort sort ./照片 --cache ./识别.sqlite3 -o ./结果`。重复执行时仍读取并计算文件哈希。命中时跳过 OCR，打印仍需渲染；模型或识别代码变化时重新识别。命令行不读取桌面人工修正。
- 任务中断后重新选择相同照片可复用已缓存的识别进度。打印和 PDF 写出不支持字节级续传。

## 网页服务

设置环境变量 STAMPSORT_PASSWORD 后执行 `./stampsort web`，访问 http://127.0.0.1:8930 。默认上传上限 1024 MiB，任务默认保留 24 小时。用 --data 指定专用数据目录后，已完成的 ZIP 和记录可在服务重启、重新登录后按原任务 ID 下载，保留时间从首次完成时起算。未指定目录时仅在本次运行中有效。运行中的任务不会在重启后继续。请保护数据目录，使用同一目录时只启动一个服务。

使用 Docker Compose 时复制 .env.example 为 .env，设置独立密码，执行 `docker compose up -d --build`。默认仅绑定本机。远程访问请配置 HTTPS。请勿提交 .env、照片或导出记录。

## 从源码构建

Linux 上安装稳定版 Rust（本地验证版本 1.100.1）、C 编译器、Make、Python 3 和 tar。首次构建需要联网下载依赖。Python 仅用于构建和打包。

```sh
make build
make check test
```

make runtime 从官方 wheel 提取并校验 ONNX Runtime 1.32.0。直接运行 cargo test 前先执行 make runtime。发布时将动态库与程序放在同一目录，也可用 ORT_DYLIB_PATH 指定库的完整路径。

Linux 交叉构建 Windows x64 还需 gcc-mingw-w64-x86-64、nsis、cabextract、curl 和 sha256sum。

```sh
rustup target add x86_64-pc-windows-gnu
make windows
```

产物位于 dist/。本地构建不会发布版本。

## 检查更新

v0.1.9 及更早版本请从 [GitHub Releases](https://github.com/eleost04/stampsort-rs/releases/latest) 手动升级一次。v0.1.10 起使用独立的 Ed25519 公钥验证 latest.json，安装前核对安装包大小和 SHA-256。Windows「立即更新」运行安装版程序。使用绿色版且希望保留绿色版时，请手动下载 ZIP，退出软件后解压替换。

「设置 → 更新」默认先试 GitHub，失败后按顺序尝试 ghfast.top、gh-proxy.com、ghproxy.net。第三方服务能看到 IP 和公开下载地址，选择「GitHub 直连」可禁用。自定义模式仅使用填写的地址，每行一个 HTTPS 前缀，最多 5 个。例如填入 `https://example.com/` 后将请求 `https://example.com/https://github.com/eleost04/stampsort-rs/releases/latest/download/latest.json`。请使用支持这种格式的服务。

发布机安装 Python 3.11+ 和 cryptography，打包并推送版本标签后执行 `scripts/publish.sh` 自动签名、发布和验证。分步验证时可运行 `python3 scripts/manifest.py`，再运行 `cargo test --release packaged_manifest -- --ignored`。将 dist/latest.json 与同版本安装包、绿色包和校验文件一起上传到同一个 GitHub Release。发布后运行 `cargo test --release published_update -- --ignored` 验证匿名下载、验签和安装包校验。签名私钥只保存在发布机，需另行安全备份，禁止提交。

## 界面测试

Linux 下完成 make build 后，可在装有 Python Playwright 和 Chromium 的环境中执行 `python3 scripts/ui_smoke.py`。如使用已安装的 Chrome，将 CHROME_BIN 设为其完整路径。测试使用临时配置和仓库内的合成素材。

## 贡献

参见 [更新记录](CHANGELOG.md)。主分支为 main。提交 Cargo.lock，使用 Conventional Commits 标题，提交前运行 make check test。变更识别逻辑请附可公开的合成测试用例，分别报告误读和待核验数量。

## 开源协议

本项目采用 [MIT 开源协议](LICENSE)，版权归 © 2026 eleost04 所有。允许使用、修改、分发及商用。分发本软件的副本或实质性部分时，须保留原版权声明和许可声明。软件按现状提供，不附带担保。

桌面和网页的 HTML、CSS、JavaScript、图标、安装模板及部分打包脚本沿用并修改自 [eleost04/stampsort](https://github.com/eleost04/stampsort)。ONNX Runtime 许可和第三方声明随二进制包提供。
