# Rust Remains

Rust Remains 是《FoE Remains》的非官方重制版。项目用 Rust 和 Bevy 重写了游戏，保留了 [Flash 原作](https://foe.ucoz.org/main_en.html)的剧情、任务和 PipBuck 界面风格。战斗可以扩展到隔壁房间，也添加了更多物理效果，修复了少量不合直觉的原版设计。

游戏支持简体中文、英语和俄语。游戏可以独立运行。GitHub Releases 提供 64 位 Windows 版。

[下载 Windows 版](https://github.com/RiverMint78/rust-remains/releases) · [在线体验](https://remains.pone.quest/) · [玩家手册（PDF）](Rust-Remains-Manual.pdf) · [反馈问题](https://github.com/RiverMint78/rust-remains/issues) · [致谢](#致谢)

**Windows 版**解压后双击 `rust-remains.exe` 即可开始游戏。请把 `data` 文件夹留在程序旁边。首次运行时，游戏会在同一目录创建 `user` 文件夹，保存进度和设置。

如果想让目录更整洁，可以删除游戏根目录里的 PDF 手册和 TXT 文件。转发游戏时请保留原压缩包里的许可声明和署名信息。

[网页体验版](https://remains.pone.quest)可在支持 WebGPU 的 64 位浏览器中直接游玩。游戏会按需下载资源，也可以在首页提前下载。如果想自己编译网页版，可以参考仓库里的[示例网站](web/)。

**Linux 原生客户端**可以从源码编译，在 X11 或 Wayland 下运行，游戏资源可直接沿用 Windows 版的 `data`。

## 存档互通

Rust Remains 支持载入和导出原作的 `.sav` 存档。原生 `.rrsav` 存档能保留更多物件状态，同一系列的补丁版本可以互通。一命模式不支持导出。

## 性能

测试用的是一台搭载 Ryzen 7 4800H 和 RTX 2060 的老笔记本。Windows 版从启动到主菜单出现用了 **1.34 秒**。

在 1080p 下，从工厂一层入口向右走进相邻房间，首次换房平均用时 **50 毫秒**。之后原路往返，换一次房平均 **12 毫秒**。

| 场景 | 实测结果 |
| --- | --- |
| 打开 PipBuck 武器页，720p | 首次约 60 毫秒，之后约 11 毫秒 |
| 同一间房内有 50 只蚂蚁、50 只血翼和 128 件掉落物 | 每次战斗和物理模拟用时约 0.35 毫秒 |

<details>
<summary>测试条件和启动耗时对比</summary>

![Rust Remains 用时 1.34 秒，原版 1.04 用时 7.19 秒。](.github/startup.svg)

两版在同一台电脑上各启动 10 次，计时到主菜单按钮出现。Steam 版不计 Steam 客户端和启动器。

换房测试用了 6 张随机生成的工厂地图，每张图各测一次首次进入，再往返 24 次，共计 288 次重复换房。计时从角色越过边界的那一步开始，到新房间的前后景和可见贴图就绪、游戏提交画面为止。武器页计时到主要贴图就绪。两项均不含显示器呈现时间。

100 个敌人同处一室的场景测了三轮，每轮记录 1,024 次无画面模拟。

</details>

## 引擎架构

项目用 **Bevy ECS** 管理角色、物件和机关的状态，由 **Avian 2D** 处理刚体碰撞，[Vello](src/vector/gpu.rs) 在 GPU 上绘制矢量角色。游戏以 **128 Hz** 独立运行物理模拟，约每 **7.8 毫秒**更新一次移动、碰撞和命中判定。画面帧率可以更高。

[房间调度器](src/play/journey/scheduler.rs)会让刚离开的房间继续模拟一段时间。一般地，距离玩家越近，房间保持活跃的时间越长。算上当前房间，最多可同时模拟 **20 间房**。

用本机的 Steam 安装目录构建 Windows 版，见[构建与校验说明](tools/README.md)。

## 致谢

感谢 Empalu 和《FoE Remains》原作团队、译者与音乐作者。完整名单见[制作与致谢](CREDITS.txt)。

- [@1685364758](https://github.com/1685364758) 为游戏添加了 [Linux 原生支持](https://github.com/RiverMint78/rust-remains/pull/1)，并在 CachyOS 上测试了客户端。

## 许可

本项目的原创代码采用 [Unlicense](LICENSE)。原作资源、译文和第三方软件各有许可条件，详见[第三方声明](THIRD_PARTY_NOTICES.txt)。
