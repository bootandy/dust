[![Build Status](https://github.com/bootandy/dust/actions/workflows/CICD.yml/badge.svg?branch=master)](https://github.com/bootandy/dust/actions)


# Dust

du + rust = dust。像 du 一样，但更直观。

# 为什么

因为我想轻松地看清我的磁盘空间都被用在了哪里。

# 演示

<p>
  <img src="media/demo.gif" alt="dust 演示 — 交互式磁盘用量分析" width="600">
</p>


仔细看上面的演示

* 我们 cd 进入一个 webapp，它的大小是 72K。

* 我们看到 `src` 文件夹占了 32K。注意条形图跳到了 44%。webapp 的一半都在 src 里

* 我们看到 `src/utils` 占了 8K。条形图跳回 11%，但 44% 处留下一道阴影，表明它是 `src` 文件夹的一部分

* 然后我们演示 -d 2 标志——显示 2 层深度的文件夹

* 我们演示 -n 5 标志——只显示 5 个条目（默认显示终端高度那么多条目）

[![Live demo by Demoshell](https://build.demoshell.com/v1/embed/badge.svg)](https://build.demoshell.com/launch?snapshot=demoshell%2Ftui%3Adust&utm_source=badge)

## 安装

### 快速安装（Linux、macOS、Windows）
```bash
curl -sSfL https://raw.githubusercontent.com/bootandy/dust/refs/heads/master/install.sh | sh
```

### Cargo <a href="https://repology.org/project/du-dust/versions"><img src="https://repology.org/badge/vertical-allrepos/du-dust.svg" alt="Packaging status" align="right"></a>

#### Cargo

- `cargo install du-dust`

#### 🍺 Homebrew（Mac OS）

- `brew install dust`

#### 🍺 Homebrew（Linux）

- `brew install dust`

#### DNF（Fedora Linux）

- `sudo dnf install du-dust`

#### Zypper（openSUSE）

- `sudo zypper install dust`

#### [Snap](https://ubuntu.com/core/services/guide/snaps-intro) Ubuntu 及[受支持的系统](https://snapcraft.io/docs/installing-snapd)

- `snap install dust`

注意：通过 `snap` 安装的 `dust` 只能访问 `/home` 目录中存储的文件。更多信息见 danie-dejager/dust-snap#2。

#### [mise](https://github.com/jdx/mise)

- `mise use -g dust`

#### [Pacstall](https://github.com/pacstall/pacstall)（Debian/Ubuntu）

- `pacstall -I dust-bin`

#### Anaconda（conda-forge）

- `conda install -c conda-forge dust`

#### [deb-get](https://github.com/wimpysworld/deb-get)（Debian/Ubuntu）

- `deb-get install du-dust`

#### [x-cmd](https://www.x-cmd.com/pkg/#VPContent)

- `x env use dust`

#### Windows：

- `scoop install dust`
- Windows GNU 版——可正常工作
- Windows MSVC 版——需要：[VCRUNTIME140.dll](https://docs.microsoft.com/en-gb/cpp/windows/latest-supported-vc-redist?view=msvc-170)

用 Scoop（或其他 Windows 包管理器）安装后，打开一个**新**终端，确保 `dust` 在你的 `PATH` 中。

#### 下载

- 从 [Releases](https://github.com/bootandy/dust/releases) 下载 Linux/Mac 二进制文件
- 解压文件：`tar -xvf _downloaded_file.tar.gz`
- 将文件移到可执行路径：`sudo mv dust /usr/local/bin/`

## 概览

Dust 旨在让你无需 sort 或 head 就能立刻看清哪些目录在占用磁盘空间。Dust 最多只会打印一条「没有权限」消息。

Dust 会列出略少于终端高度数量的最大子目录或文件，并智能地向下递归目录树去找更大的那些。不需要 '-d' 标志，也不需要 '-h' 标志。最大的子目录会以彩色显示。

条形图上的不同颜色：它们代表合并后的树层级与磁盘用量。灰色深浅用来表明子文件夹属于哪个父文件夹。例如看上面的截图，`.steam` 文件夹占了 44% 的空间。从 `.steam` 的条形图向上有一条浅灰色线，所有这些文件夹都在 `.steam` 里面，所以删掉 `.steam`，那些东西就都没了。

如果你是新用户，我建议试着调整 `-n` 参数。`dust -n 10`、`dust -n 50`。

## 用法

```
Usage: dust
Usage: dust <dir>
Usage: dust <dir>  <another_dir> <and_more>
Usage: dust -p （full-path — 显示子目录的完整路径）
Usage: dust -s （apparent-size — 显示文件长度，而非它占用的磁盘空间）
Usage: dust --shared-blocks （写时复制克隆之间共享的块只计一次。macOS 14+：互为完整 APFS 克隆的文件，如来自 `cp -c`；之后被部分重写的克隆仍按完整大小计。Linux：btrfs、XFS、OCFS2 和 bcachefs 上通过 reflink 共享的块，如来自 `cp --reflink`；在这些文件系统上更慢，因为每个文件都会被打开）
Usage: dust -n 30  （显示 30 个目录，而非默认数量 [默认是终端高度]）
Usage: dust -d 3  （显示 3 层子目录）
Usage: dust -D （只显示目录，如 dust -D）
Usage: dust -F （只显示文件 — 找出你最大的文件）
Usage: dust -r （反转输出顺序）
Usage: dust -o si/b/kb/kib/mb/mib/gb/gib （si — 以 1000 的幂打印大小。其他选项以该格式打印）
Usage: dust -X ignore  （忽略所有名为 'ignore' 的文件和目录）
Usage: dust -x （只显示同一文件系统上的目录）
Usage: dust -b （不显示百分比、不绘制 ASCII 条形图）
Usage: dust -B （--bars-on-right — 百分比条形图移到屏幕右侧）
Usage: dust -i （不显示隐藏文件）
Usage: dust -c （无颜色 [单色]）
Usage: dust -C （强制使用颜色）
Usage: dust --dim （调暗百分比条形图，在深色终端上降低亮度）
Usage: dust -f （按文件数计而非磁盘空间 [按 inode 计，要包含重复 inode 请用 dust -f -s]）
Usage: dust -t （按文件类型分组）
Usage: dust -z 10M （min-size，只包含大于 10M 的文件）
Usage: dust -e regex （只包含匹配此正则的文件，如 dust -e "\.png$" 会匹配 png 文件）
Usage: dust -v regex （排除匹配此正则的文件，如 dust -v "\.png$" 会忽略 png 文件）
Usage: dust -L （dereference-links — 将符号链接当作目录并进入其中）
Usage: dust -P （禁用进度指示器）
Usage: dust -T （设置 walker 线程数。默认是 CPU 核心数。对于 NFS 或远程挂载等高延迟存储，更多线程可以通过重叠并发 stat 调用来加速遍历）
Usage: dust -R （供屏幕阅读器使用。移除条形图/符号。增加一列：深度级别。（可能还想配合 -p 显示完整路径））
Usage: dust --skip-total （不显示总计行）
Usage: dust -z 40000/30MB/20kib （排除输出中小于 40000 字节 / 30MB / 20KiB 的文件/目录）
Usage: dust -j （以 JSON 形式打印目录，试试：dust -j  | jq）
Usage: dust --files0-from=FILE （从 FILE 读取以 NUL 分隔的文件路径；若 FILE 为 '-'，从标准输入读取）
Usage: dust --files-from=FILE （从 FILE 读取以换行分隔的文件路径；若 FILE 为 '-'，从标准输入读取）
Usage: dust --collapse=node-modules 会让 node-modules 文件夹在显示中保持折叠，而不是递归展开
Usage: dust --dim 调暗条形图显示
```

## 配置文件

Dust 有一个配置文件，可以在其中设置上述选项。
位置是 `$XDG_CONFIG_HOME/dust/config.toml`（回退到
`~/.config/dust/config.toml`）或 `~/.dust.toml`
```
$ cat ~/.config/dust/config.toml
reverse=true
limit-filesystem=true
```
键名使用 kebab-case 的长标志名。更完整的示例见 [config/config.toml](config/config.toml)。

## 替代品

- [NCDU](https://dev.yorhel.nl/ncdu)
- [dutree](https://github.com/nachoparker/dutree)
- [dua](https://github.com/Byron/dua-cli/)
- [pdu](https://github.com/KSXGitHub/parallel-disk-usage)
- [dirstat-rs](https://github.com/scullionw/dirstat-rs)
- `du -d 1 -h | sort -h`

## 为什么用 Dust 而不是替代品

Dust 在处理大量小文件和目录时就是能做对的事。Dust 保持输出简洁，只显示大的条目。

ncdu、baobab 之类的工具会给你目录大小的视图，但你无从知道最大的文件在哪里。例如目录 A 可能比目录 B 大，但实际上最大的文件在 B 里而不是 A。靠这些工具很难发现这一点，而 Dust 会在树层级中清晰地显示出大文件

Dust 不会重复计算硬链接（除非你想用 `-s`）。

输入 `dust -n 90` 会显示你最大的 90 个条目。`-n` 不完全像 `head -n` 或 `tail -n`，dust 很智能，会挑选最大的条目
