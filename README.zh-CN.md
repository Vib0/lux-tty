<div align="center">

<p><picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/art/logo-on-dark.svg">
  <img src="docs/art/logo-on-light.svg" height="64" alt="Lux">
</picture></p>

**现代 SSH 终端，内置 SFTP、RDP、VNC 和 X11。**

快速而灵活。用一个会话管理器管理所有服务器。

[English](README.md) &nbsp;·&nbsp; [网站](https://lux.vibo.sh) &nbsp;·&nbsp; [Wiki（英文）](docs/wiki/index.md) &nbsp;·&nbsp; [下载](https://github.com/Vib0/lux-tty/releases/latest)

**Windows 便携版：** [Lux.exe](https://github.com/Vib0/lux-tty/releases/latest/download/Lux.exe)，单个文件，无需安装

</div>

![Lux 的三个窗口](docs/shots/cover.png)

## 简介

Lux 是 SSH 终端和会话管理器，可替代 MobaXterm，更快、更简单。

- 使用 Rust 编写，基于 Ghostty 的终端引擎 [libghostty](https://ghostty.org)
- 文件列表跟随 `cd`，可在内置编辑器中打开文件，也可通过 `sudo` 以 root 身份打开
- 自动发现 Proxmox、Docker 和 Podman 的容器和虚拟机，以及 tmux、screen 和 herdr 会话
- 广播：同时向多台服务器输入
- 内置 RDP\*、VNC 和 X11\*，VNC 仅通过 SSH 连接
- 跳板机、SSH 证书、端口转发、SOCKS
- 保存的密码在本机加密
- 可从 MobaXterm、PuTTY、mRemoteNG 等导入主机（不导入密码）

免费，采用 MIT 许可证。没有付费版，无需账户，不收集遥测数据。

\* RDP 仅支持 Windows，X11 支持 Windows 和 Linux

## 安装

**Windows**：下载 [Lux-Setup.exe](https://github.com/Vib0/lux-tty/releases/latest/download/Lux-Setup.exe)，或便携版 [Lux.exe](https://github.com/Vib0/lux-tty/releases/latest/download/Lux.exe)。文件没有代码签名：首次启动时请选择“更多信息”，然后选择“仍要运行”。也可以使用 Scoop：

```powershell
scoop bucket add lux https://github.com/Vib0/scoop-lux
scoop install lux-tty
```

**macOS**：在“终端”中粘贴（[查看脚本](https://github.com/Vib0/lux-tty/blob/main/scripts/install-mac.sh)）：

```sh
curl -fsSL https://raw.githubusercontent.com/Vib0/lux-tty/main/scripts/install-mac.sh | bash
```

**Linux（预览版，仅 x86-64）**：在终端中粘贴（[查看脚本](https://github.com/Vib0/lux-tty/blob/main/scripts/install-linux.sh)）：

```sh
curl -fsSL https://raw.githubusercontent.com/Vib0/lux-tty/main/scripts/install-linux.sh | bash
```

在 Linux 上，中文界面需要安装中文字体，例如 Noto Sans CJK。

## 语言

当系统语言为简体中文时，界面显示为中文。可在“设置 > 常规 > 语言”（Settings > General > Language）中更改。

中文界面和本页的翻译为自动生成，欢迎[指正](https://github.com/Vib0/lux-tty/issues/23)。

更多内容请参阅[英文 README](README.md)。
