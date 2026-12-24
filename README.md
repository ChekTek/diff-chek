# diff-chek

A git diff viewer for your terminal, inspired by [Zed](https://zed.dev). It works with touch, mouse or keyboard.

![diff-chek running on an iPad](docs/diff-chek-on-ipad.png)

## Install

You need [Rust](https://rustup.rs) and git.

```sh
cargo install --git https://github.com/ChekTek/diff-chek
```

## Use

Run it inside a git repo:

```sh
diff-chek        # uncommitted changes
diff-chek main   # everything since you branched from main
```

- Scroll through every changed file in one view, split or unified.
- Tap **Expand** to see a whole file.
- Tap the branch name to compare against something else.
- Leave it open while you work. It refreshes by itself.

Run `diff-chek --help` for keyboard shortcuts. Press `q` to quit.

## License

[MIT](LICENSE)
