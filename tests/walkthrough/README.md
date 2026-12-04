# Terminal walkthrough

The harness runs in disposable Git repositories with isolated config and state. It captures normalized terminal screens and checks syntax colors separately.

Prerequisites: `hc`, `git`, `python3`, and the Helix runtime installed by `just runtime`.

For a terminal behavior change, keep a baseline build and capture both versions using the same harness. The first argument to the script is the directory containing the baseline `gritui` binary.

```sh
tests/walkthrough/walkthrough.sh /path/to/baseline/bin target/screens-before
just walkthrough
diff -ru target/screens-before target/screens
```

`just walkthrough` builds the current checkout and writes its captures to `target/screens`. Explain intended differences and investigate unexpected ones.
