# 从 Steam 安装目录或 ZIP 构建

在 Windows 上用 **PowerShell 7.4 或更高版本**打开仓库根目录。构建脚本只读取原版文件，生成的内容都放在 `.build/`。

## 先检查原版文件

这一步只需要 PowerShell 和 Python 3.11 或更高版本。下面两条命令任选一条。

```powershell
./tools/Build.ps1 'D:\Steam\steamapps\common\Remains' -CheckOnly
./tools/Build.ps1 'D:\备份\Remains.zip' -CheckOnly
```

- **目录**可以指向 Steam 库、`steamapps`、`common`、`Remains` 或其下的 `DLC`。有多个 Steam 库时，选装有游戏的那个。
- **ZIP** 可以压缩整个游戏目录，也可以只压缩 `DLC` 或其中的文件。保留子目录结构，让 `pfeUI.swf`、`Rooms/` 和 `Music/` 位于同一层。脚本优先读取 `DLC`，不会拼接两套不完整的文件，也不会继续解压内层 ZIP。

脚本按[参考清单](../original/manifests/steam-26511491.csv)查找用到的文件。小更新改变了文件内容时，脚本列出差异，继续检查 SWF 文件头和长度，解析地图、物品、剧情和三种语言的文本，并核对地图中的对象和物品引用。缺文件、同名文件冲突或解析失败时，检查会停止。

`-CheckOnly` 不更新缓存，也不编译。图形能否导出、音乐能否解码、游戏能否启动，留到完整构建时验证。

## 构建可运行的游戏

还需要安装以下工具。

- Rust 1.101 或更高版本，使用 `x86_64-pc-windows-msvc` 工具链。安装 Visual Studio 的「使用 C++ 的桌面开发」工作负载、Windows SDK 和 CMake。
- Python 的 Pillow 库，可用 `python -m pip install Pillow` 安装。
- Node.js 22 或更高版本、Java 和支持 `libopus` 的 FFmpeg。确保终端能运行 `cargo`、`python`、`node`、`java` 和 `ffmpeg`。
- [JPEXS Free Flash Decompiler](https://github.com/jindrapetrik/jpexs-decompiler/releases) 的完整发行包。解压到仓库的 `.tool/ffdec/`，保留 `ffdec.jar` 和同级的 `lib/` 等目录。

去掉 `-CheckOnly` 即可构建。完整构建会自动执行输入检查。

```powershell
./tools/Build.ps1 'D:\Steam'
./tools/Build.ps1 -Source 'D:\备份\Remains.zip' -Zip
```

脚本会用打包后的程序分别检查中文教程、英文营地和俄文调试存档。三项通过后才更新 `.build/Rust-Remains-v<版本号>/`。打开里面的 `rust-remains.exe` 就能玩。已有的 `user/` 存档和设置会保留。

| 选项 | 用途 |
| --- | --- |
| `-Zip` | 额外生成或替换 `.build/Rust-Remains.zip`。只打包游戏、手册和声明等发布文件，排除存档和设置。 |
| `-ReuseArt` | 重新检查输入，尽量复用已导出的图形和音效。原版文件有变化时自动重建。 |
| `-FromStage` | 使用上次完整导出的中间文件，省略输入路径。只改了 Rust 代码时可用。 |
| `-Optimized` | 用单个代码生成单元编译发布版，耗时更长。 |
| `-Verify` | 额外运行 Python 和 Rust 测试，包含针对已知原版内容的回归检查。 |

## 排查问题

- **找不到原版文件**　检查 ZIP 内是否有解开的 `pfeUI.swf` 和地图、音乐等原始文件。Rust Remains 的发布包里只有处理过的资源，不能作为输入。
- **检查通过，导出失败**　先看最早报错的步骤和文件名。每次导入的文件大小和 SHA-256 记录在 `.build/import/manifest.csv`，图形导出日志在 `.build/reference/work/`，启动检查日志在 `.build/temp/`。原版更改了资源结构时，可能还要更新对应的导出工具。
- **想重新开始**　原版文件放在 `.build/` 外。关闭游戏后可以清理 `.build/import/` 和 `.build/reference/`，再传入原版路径构建。保留游戏目录里的 `user/`。

中文包直接使用 [zh.csv](../content/lang/zh.csv) 中的完整译文。只改中文时，保留 `kind`、`id` 和按键占位符，修改 `text` 列即可。按键绑定、头像和样式从原始资源读取。英文和俄文使用原版文本及[项目修订表](../content/lang/)。
