# simula-rs

A compiler for Simula 67, written in Rust, producing native code through C or
libgccjit, with calling Simula from C designed in from the start.

See [docs/design.md](docs/design.md) for the design.

## Building and running

```sh
cargo build --release
target/release/simc hello.sim        # produces ./hello
./hello
```

`simc` needs a C compiler (`cc`, or `$CC`, or `--cc`).  The runtime in
`runtime/` is built into `simc` and compiled together with each program.

Useful options:

| option | effect |
|---|---|
| `-o FILE` | name of the executable |
| `-S`, `--emit-c` | write the generated C instead of compiling it (`-o -` for stdout) |
| `--emit-sir` | write the intermediate form |
| `--no-line` | leave out `#line` directives in the C |
| `-g`, `-O LEVEL` | passed to the C compiler |
| `--keep-c` | keep the generated C next to the executable |

Besides Simula's standard environment, programs have the command line and
the environment: `Argc` and `Argv` as in cim (the number of words, the
program's name included, and the address of the C argument vector), the text
array `arguments(0:Argc-1)`, and `getenv(name)`, which gives `notext` for a
variable not set.

Compiled programs read a few environment variables:

| variable | effect |
|---|---|
| `SIMULA_STACK_KB` | size of each detachable object's stack (default 256) |
| `SIMULA_GC_STATS` | report each garbage collection on standard error |
| `SIMULA_GC_STRESS` | collect before every allocation, to find missing roots |

## Layout

| path | contents |
|---|---|
| `crates/simc-syntax` | lexer, parser, AST, source positions and diagnostics |
| `crates/simc-sema` | name resolution and type checking into the HIR |
| `crates/simc-sir` | the intermediate form, the lowering into it, and its dump |
| `crates/simc-backend-c` | C generation from SIR |
| `crates/simc` | the driver |
| `runtime/` | `libsimrt`: `simrt.h` and `simrt.c`, and the stack switching for coroutines in `switch*.S` ([porting](docs/porting.md)) |
| `tests/programs` | Simula programs with the output cim gives for them |
| `tests/errors` | Simula programs simc must reject, with the error expected |

## Testing

```sh
cargo test
```

compiles every program in `tests/programs` with `simc`, runs it, and compares
its output with the `.expected` file beside it.  Those files come from cim, the
reference implementation; `tests/update-expected.sh` regenerates them (it needs
`cim` on `PATH`).  A program reads `NAME.input` on standard input and gets the
lines of `NAME.args` as arguments, where those exist.
A program that ends in a run-time error has a `NAME.stderr` with cim's message;
simc's must name the same source line.  Where cim gets a program wrong, its
first line says the expected output is written by hand, and the script leaves
it alone.

Each program in `tests/errors` must fail to compile: its first line,
`! error on line N: TEXT;`, gives the line and part of the message.

`SIMULA_GC_STRESS=1 cargo test` runs the same tests collecting before every
allocation.

With `CC` naming a cross compiler and `SIMC_TEST_RUNNER` an emulator to run
the programs under, the same tests check another target; see
[docs/porting.md](docs/porting.md).

## Licence

simula-rs is free software under the GNU General Public License, version 2 or
(at your option) any later version; see [COPYING](COPYING).  The runtime in
`runtime/` carries an exception that lets programs compiled with simc be
distributed under any terms; see [runtime/EXCEPTION](runtime/EXCEPTION).
