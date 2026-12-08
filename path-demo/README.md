# path-demo

在仓库根目录运行以下命令，观察 `PathBuf` 的比较、拼接和文件查找行为。案例使用 Rust Edition 2024，通过 `tempfile` 创建独立的临时目录并在运行结束时清理。

```bash
cd path-demo
cargo run
cargo test
```

| 操作 | 运行时观察 |
| --- | --- |
| 比较 `Foo.txt` 和 `foo.txt` | 路径组件比较区分文件名大小写，结果为 `false`，与文件是否存在无关。 |
| 用 `as_os_str().eq_ignore_ascii_case(...)` 比较 | 上例返回 `true`。该方法只忽略 ASCII 字母大小写，按整个路径的拼写比较。 |
| 比较 `a/./b//` 和 `a/b` | 中间的 `.`、重复分隔符和尾部分隔符在组件比较时可被忽略，结果为 `true`。 |
| 比较 `a/../b` 和 `b` | 结果为 `false`。如果 `a` 是符号链接，经过它再走到父目录可能改变实际位置。 |
| 构造 `~/Foo.txt` | 这是以字面目录名 `~` 开头的相对路径。Rust 不会像 shell 一样展开用户主目录。 |
| 把绝对路径传给 `join` | 返回的路径取自绝对路径参数，原来的基目录被替换。 |
| 在磁盘上创建 `foo.txt`，再查询 `Foo.txt` | `canonicalize` 会访问文件系统并解析符号链接。匹配成功时打印返回的绝对路径，大小写敏感的卷上会打印 `not found`。返回路径的大小写拼写没有跨平台保证。 |
| 对缺失的 `missing.txt` 调用 `canonicalize` | 返回 I/O 错误 `NotFound`。仅构造或拼接路径则不要求文件存在。 |
