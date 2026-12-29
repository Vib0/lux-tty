# Fuzzing

Two targets get broken input, made with [cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz):

- `terminal`: what a server sends, with resizing, scrolling, searching, selecting and keys in between.
- `import`: a file picked in "Import from a file", in every format Lux reads, and merging it into the list.

`.github/workflows/fuzz.yml` runs both every night. On Linux, with `cargo install cargo-fuzz`:

```
export RUSTC_BOOTSTRAP=1
cargo fuzz run terminal fuzz/corpus/terminal fuzz/seeds/terminal -- -dict=fuzz/terminal.dict -fork=4
```

An input that makes it fail is kept in `fuzz/artifacts/`. `cargo fuzz run terminal <file>` tries it again, and
`cargo fuzz tmin terminal <file>` makes it smaller.

The log on GitHub only names the target that failed, because everybody can read it. Report what you find as
`SECURITY.md` describes, not in an issue. The input belongs into `fuzz/seeds/` with the fix.

The engine is the one in `vendor/`, so the fuzzer sees which lines of Lux an input reaches, and not those of the
engine. `terminal.dict` has the escape sequences to make up for that.
