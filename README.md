# StampSort RS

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

- 桌面照片库按 Ctrl+F 搜索文件名或日期，点击列表按钮切换浏览方式。筛选只影响浏览，导出仍覆盖整批符合条件的照片。
- 点击「核验」直接打开第一张待核验照片。预览时可滚轮缩放、拖动查看，双击切换放大和复位，左右方向键切换照片，Esc 关闭。
- 网页端可在上传前移除文件或清空选择。每页最多显示 100 项，处理全部已选项。完成后可只看待核验和失败项。

## 识别范围

目前适配横版 2400 × 1800 模板，时间行左上角为 (190, 1550)，宽 530、高 100 像素。也可直接输入同尺寸的时间行。宽度至少 1200 像素的 4∶3 横版缩放图（允许高度有 1 像素取整偏差）会按比例取样，并要求第三个小模型给出相同时间。其他尺寸进入待核验。请只导入带此水印的照片，将无水印存档单独保存。白色笔画预筛可排除纯色等明显不符合模板的区域，但不能保证检出所有无水印原图。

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

产物位于 dist/。Windows 更新功能沿用上游验签公钥，需为新项目发布对应的签名清单和安装包才能使用。本地构建不会发布版本。

## 界面测试

Linux 下完成 make build 后，可在装有 Python Playwright 和 Chromium 的环境中执行 `python3 scripts/ui_smoke.py`。如使用已安装的 Chrome，将 CHROME_BIN 设为其完整路径。测试使用临时配置和仓库内的合成素材。

## 贡献与许可

参见 [更新记录](CHANGELOG.md)。主分支为 main。提交 Cargo.lock，使用 Conventional Commits 标题，提交前运行 make check test。变更识别逻辑请附可公开的合成测试用例，分别报告误读和待核验数量。

采用 MIT 许可。桌面和网页的 HTML、CSS、JavaScript、图标、安装模板及部分打包脚本沿用并修改自 [eleost04/stampsort](https://github.com/eleost04/stampsort)。ONNX Runtime 许可和第三方声明随二进制包提供。
