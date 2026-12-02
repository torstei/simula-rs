# simula-rs

A compiler for Simula 67, written in Rust, producing native code through C or
libgccjit, with calling Simula from C designed in from the start.

See [docs/design.md](docs/design.md) for the design.

## Installing

Debian packages for amd64 and arm64 (Ubuntu 24.04, Debian 13 or later) are in
an apt repository on GitHub Pages:

```sh
sudo install -d -m 0755 /etc/apt/keyrings
curl -fsSL https://torstei.github.io/simula-rs/simula-rs.gpg \
  | sudo tee /etc/apt/keyrings/simula-rs.gpg > /dev/null
echo "deb [signed-by=/etc/apt/keyrings/simula-rs.gpg] https://torstei.github.io/simula-rs stable main" \
  | sudo tee /etc/apt/sources.list.d/simula-rs.list
sudo apt update
sudo apt install simc
```

The repository is signed with `packaging/simula-rs.asc`; the packages are
also attached to each [release](https://github.com/torstei/simula-rs/releases).
A tag `vX.Y.Z` matching the version in `Cargo.toml` makes a release: the
release workflow builds and tests the packages, attaches them, and adds them
to the repository.

## Building and running

```sh
cargo build --release
target/release/simc hello.sim        # produces ./hello
./hello
```

`simc` needs a C compiler (`cc`, or `$CC`, or `--cc`).  The runtime in
`runtime/` is built into `simc` and compiled together with each program.

A second backend generates code through libgccjit instead of C, in the
compiler's own process, with debug information pointing at the Simula
source.  It needs libgccjit's development files (`libgccjit-14-dev` or
later) to build, and is left out unless asked for:

```sh
cargo build --release --features simc/gccjit
target/release/simc --backend gccjit hello.sim
```

The runtime stays C, so a C compiler still compiles it and links the
program.  `SIMC_BACKEND=gccjit` makes it the default.

Useful options:

| option | effect |
|---|---|
| `-o FILE` | name of the executable, or of the object file with `-c` |
| `-c` | compile to an object file without linking |
| `-I DIR` | look for module interfaces in `DIR` too |
| `-J DIR`, `--interface-dir DIR` | write a module's interface in `DIR` |
| `--interface-only` | check a module and write only its interface |
| `-l LIB`, `-L DIR` | passed to the linker, as are object files and C files given |
| `--write-headers DIR` | write simc's C headers, for C code calling back into Simula |
| `-S`, `--emit-c` | write the generated C instead of compiling it (`-o -` for stdout) |
| `--emit-sir` | write the intermediate form |
| `--no-line` | leave out `#line` directives in the C |
| `-shared` | compile a module to a shared object, `lib<module>.so`, that registers itself when loaded; programs importing the module link it |
| `--register` | make a module's object register itself in the runtime's registry when it is loaded (`-shared` does) |
| `-Wl,OPTION` | passed to the linker, such as `-Wl,-rpath,DIR` to find a shared object |
| `-fPIC` | position-independent code, for objects that go into a shared object |
| `-rdynamic` | export the runtime's symbols from the program, for shared objects it loads |
| `--backend c\|gccjit` | generate code through C (the default) or libgccjit |
| `-g`, `-O LEVEL` | debug information and optimisation level |
| `--keep-c` | keep the generated C next to the executable |

### Texts and characters

Texts are bytes, as in cim: UTF-8 in the source stays UTF-8 in the program's
texts and output, a `character` is a byte, and `length` counts bytes.
Unlike cim, simc accepts any UTF-8 in text constants.

### Modules

A module is a file of class and procedure declarations, compiled separately
and imported with an external declaration, as in cim:

```sh
simc -c shapes.sim          # shapes.o and the interface shapes.simi
simc -c more.sim            # more.sim says: external class shapes;
simc main.sim               # main.sim says: external class shapes, more;
```

A module is always compiled to an object file, and also gets its interface,
`NAME.simi`: the module's source with a header naming the modules it was
compiled against and a hash of all that.  The interface is written next to
the object file unless `-J` says otherwise, and found in the current
directory or a directory given with `-I`; it is rewritten only when the
module has changed, so build tools rebuild only what depends on a real
change.  As in cim, an external identification names the module's file
instead, with or without `.sim` or `.simi`: `external class point =
"lib/geometry.sim";` reads `lib/geometry.simi`, and `point` is then a class
the module declares.  The identification `"<NAME>"` names a module built
into simc.  As in cim, importing a module also makes visible what it imports.
A program is linked with the object files of the modules it imports,
directly or not.  Importing a module compiled against an older version of
another is an error, naming the module to compile again.

A module can be a shared library instead:

```sh
simc -shared shapes.sim                     # libshapes.so and shapes.simi
simc -shared more.sim                       # libmore.so, needing libshapes.so
simc main.sim -Wl,-rpath,'$ORIGIN'          # linked with libmore.so and libshapes.so
```

The interface then names the shared object as the module's object, and a
program importing the module links that in place of an object file; it finds
the library beside the interface if it has been moved since it was built.
The program records the library by its file name, so `-Wl,-rpath,DIR`, or
`LD_LIBRARY_PATH`, tells it where to look when it runs.  One runtime, the
program's, serves the program and its libraries.  A library built with
`-shared` also registers its module, which `sim_start` runtimes then find
(see below).

### Files

The file classes of the standard, from `file` to `directbytefile`, are
written in Simula (`runtime/environment.sim`), the reading, writing and
editing being the runtime's, and `sysin` and `sysout` are objects of
`infile` and `printfile`, reading standard input and writing standard output
with images of 80 characters.  A program and a module run as if inside
`inspect sysin do inspect sysout do`, so `outtext(t)` is `sysout.outtext(t)`.

`setaccess` takes the standard's modes, in any case, with its defaults.
Unlike cim, simc keeps a `noshared` file, the default for every file but
the infiles, to itself: `open` locks it with `flock`, exclusively, and an
infile, `shared` by default, with a shared lock, so `open` gives false while
another program, or another file object, holds the file in a way that
excludes it.  The locks are advisory, so only programs that lock are kept
out.  `purge` removes the file at `close`, which cim 5.1 is built without.

A printfile breaks its output into pages of 60 lines, with a form feed
before each new page, as the standard has it; `sysout`'s pages have no end,
as in cim.

A directfile holds its images as cim does, each followed by a line end, so
that a directfile of 80-character images is a text file of 80-character
lines; an image never written, or deleted, is NULs.  Unlike cim, simc
locks: `lock(t, i, j)` waits up to `t` seconds for the images `i` to `j`,
or the whole file for 0 and 0, giving 0 once it has them, -1 when the time
runs out, -2 for images outside the file and -3 when the system cannot
lock the file.  The locks are advisory `fcntl` locks of the open file, so
two directfile objects on one file keep each other out as two programs
do; a `noshared` file, the default, is the program's alone already, so
locking is for files made `shared`.  `checkpoint` waits until what was
written is on disk.

The bytes of the byte files are octets: `bytesize` is 8 once the file has
been opened, and `setaccess` takes `bytesize:8` and `bytesize:0`, the
default, alone.  A directbytefile locks bytes as a directfile locks images.

### Calling C

An external C procedure declares a C function with a Simula heading, as in
cim:

```simula
external C procedure count_in is
   integer procedure countin(t, len, c); text t; integer len; character c;;
```

Values are passed as cim passes them: integers as `long`, reals as `double`,
characters and booleans as `char`; a text by value as a new NUL-terminated
copy, by reference (the default) as the address of its first character; an
array as the address of its first element, of a copy when by value; and a
simple value by reference or by name as a pointer to the variable.  A text
result is copied from the C string.  The C function is linked from an object
or C file given to `simc`.

A procedure parameter lets C call back into Simula, through
`cim-callback.h` as in cim: the C function gets a `cim_proc`, keeps it as a
`cim_callback` for as long as it needs it, and calls it with `cim_call`, a
format string giving the arguments' types.  The actual procedure may be a
procedure attribute of an object, reached remotely or by inspect, and what
it uses stays alive while the callback exists.  C files given to `simc` are
compiled against simc's headers; `simc --write-headers DIR` writes them out
for C code built separately.

### Calling Simula from C

A module marks the classes and procedures C programs may use with `export`,
which is not part of Simula; `simc -c` then also writes a header, next to the
object file, declaring a C function for each:

```simula
export class account(owner, balance); text owner; real balance;
begin
   procedure deposit(amount); real amount; balance := balance + amount;
end;
```

```c
#include "bank.h"

int
main (int argc, char **argv)
{
  sim_start (argc, argv);                  /* first: the runtime, sysin, sysout */
  sim_handle a = bank_account_new ("Ada", 100.0);
  bank_account_deposit (a, 25.5);
  sim_handle_free (a);
  sim_stop ();                             /* last: writes what is left in sysout */
  return 0;
}
```

An exported procedure is `MODULE_PROC`; an exported class gets a constructor
`MODULE_CLASS_new`, taking the parameters of its prefixes and its own, and
`MODULE_CLASS_PROC` for each procedure attribute declared in it and each of
its virtual procedures, bound by the object's class, taking the object first.
Integers, reals, booleans and characters are `long`, `double`, `bool` and
`char`; a text goes in as a C string, copied, and comes out as a new C string
the caller frees, `NULL` for notext; an object is a `sim_handle`, `NULL` for
none, which keeps it alive until `sim_handle_free`.  Parameters by name, and
of other types, cannot be exported.  The program is linked with
`simc -o prog main.c bank.o`.  The Simula code they reach may use coroutines.

`sim_start` makes a runtime, with its own heap, stacks, sysin and sysout, and
returns it, entered on the calling thread; `sim_stop` frees it.  A process may
have several runtimes, on different threads at the same time, which share
nothing: an object, handle or callback works only in the runtime that made it.
A thread calls exported functions only while it works in a runtime, and a
runtime is used by one thread at a time.  Another thread takes it over after
the first has called `sim_runtime_leave`, by calling `sim_runtime_enter` with
the runtime `sim_start` returned, and leaves it again when done.

A run-time error ends the process, except in a runtime on a thread other than
the process's main one: there it ends only that thread, so a failing runtime
does not take its host with it.  `sim_runtime_error` gives the message with its
position (it is `NULL` for a runtime that has not failed).  `sim_runtime_free`
frees a runtime that is not in use, whether it failed or one thread has left it
idle, from any thread, including one that works in a runtime of its own; a
failed runtime is freed without running Simula's shutdown, so output it had not
flushed is lost.

`sim_start` and `sim_stop` are for C code that runs Simula of its own, in
`main` or in a thread of its own.  C code called from a Simula program, through an
external C procedure or a callback on the same thread, is already inside a
running program: it calls exported functions directly.

#### Finding classes and procedures by name

A host that does not know a module's names when it is compiled can find them
at run time.  Every module `simc -c` compiles describes its top-level classes
and procedures, and each class's variables, procedures and virtual procedures,
in `MODULE__module`, which the header written next to the object file
declares, whether or not the module exports anything.  The host starts a
runtime with the modules it wants, and finds classes, makes instances, calls
methods and reads and assigns attributes through it, with `sim-lookup.h`
(`simc --write-headers DIR` writes it):

```c
#include "sim-lookup.h"
#include "bank.h"

static const sim_module *const modules[] = { &bank__module, NULL };
sim_runtime *rt = sim_start_with (argc, argv, sim_modules_array (modules));
const sim_xclass *account = sim_find_class (rt, "account");
sim_handle a = sim_create_instance (rt, account,
    (sim_value[]) { sim_text_value ("Ada"), sim_real_value (100.0) }, 2);
sim_call_method (rt, a, sim_find_method (rt, account, "deposit", 0),
                 (sim_value[]) { sim_real_value (25.5) }, 1);
```

A host with many runtimes, or one that loads modules as shared objects, need
not list them for each runtime.  A module compiled with `simc -shared` is a
shared object that registers itself in a process-wide registry when it is
loaded, and every runtime `sim_start` makes finds its names, on any
thread, also when it was started before the load.  A runtime started with
`sim_start_with (argc, argv, provider)` finds its modules through that
*provider* instead: a fixed list from `sim_modules_array`, the registry less
some of its modules, or anything the host writes.  A program that loads the
shared objects with `dlopen`, instead of linking them, is linked with
`-rdynamic`, for them to find the runtime.  Modules are never removed from the registry, so a shared object that registered stays
loaded.

Names are found without regard to case.  Arguments are checked against the
description, and a mismatch is an error naming the procedure and the parameter.
Integers, reals, booleans, characters, texts, objects and arrays of integers,
reals, booleans or characters can be passed; other types are described but
cannot be passed yet.  An array is passed as its element type, its bounds and
the caller's elements laid out row by row (`sim_array_value`, or
`sim_arglist_array1` and `_array2`): they are copied into a Simula array, and
copied back after the call when the parameter is by reference, as it is unless
declared `value`.  An array attribute is read into a result, which holds its own
copy (`sim_result_array_dims`, `_lower`, `_upper`, `_int`, ...), and assigned
from an array like a parameter.  Attributes that a class's heading
protects or hides are found only if the host allows it.

Code that cannot build a `sim_value`, such as Simula calling through an external
C procedure, passes its arguments in a `sim_arglist` and reads the answer from a
`sim_result`, each made, filled, read and freed with plain functions
(`sim_arglist_int`, `sim_arglist_text`, `sim_result_int`, `sim_result_text`, ...).
They belong to the caller and need no runtime, so they can be handled on any
thread; `sim_call_method_with` and its relatives take and fill them.  A text put
in a list is copied, and a text in a result belongs to it until the result is
used again.  `tests/modules/embedded-simula` is a Simula class that owns another
Simula runtime on a thread of its own through these.

Programs are linked
with `--gc-sections`, and modules compiled with a section for each function, so
the descriptions of a module the host does not add are not in the program.

Besides Simula's standard environment, programs have cim's `Argc` and `Argv`:
the number of command-line words, the program's name included, and the
address of the C argument vector.

### The command line and the environment

The module `sysenv`, built into simc, gives the command line and the
environment variables to a program that imports it by its identification,
`"<sysenv>"`, which leaves the name `sysenv` free for a module of the
program's own:

```simula
external class sysenv = "<sysenv>";
ref(commandlinearguments) args;
ref(environmentinformation) env;
args :- getarguments;    ! args.arguments(0) is the program's name
env :- getenv;           ! env.lookup("HOME"), env.defined("HOME")
```

Each kind of information is an object of a class of its own, holding copies
made when the procedure is called, and nothing more: `count` gives the
number of words or variables, `lookup` a variable's value, or `notext` if
it is not set, and `defined` whether it is set at all.  A test can make its
own, with `new commandlinearguments(words)` or
`new environmentinformation(names, values)` on text arrays it fills in.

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
| `crates/simc-backend-gccjit` | native code from SIR through libgccjit |
| `crates/simc` | the driver |
| `runtime/` | `libsimrt`: `simrt.h` and `simrt.c`, the collector (`gc.c`), lookup by name (`lookup.c`, `sim-lookup.h`), and the stack switching for coroutines in `switch*.S` ([porting](docs/porting.md)) |
| `tests/programs` | Simula programs with the output cim gives for them |
| `tests/errors` | Simula programs simc must reject, with the error expected |
| `tests/modules` | programs with the modules they import, and the output cim gives |
| `packaging` | the Debian package, the man page, and the apt repository's scripts |

## Testing

```sh
cargo test
```

compiles every program in `tests/programs` with `simc`, runs it, and compares
its output with the `.expected` file beside it.  Those files come from cim, the
reference implementation; `tests/update-expected.sh` regenerates them (it needs
`cim` on `PATH`).  A program reads `NAME.input` on standard input, gets the
lines of `NAME.args` as arguments, and runs with the `NAME=VALUE` lines of
`NAME.env` added to its environment, where those exist.
A program that ends in a run-time error has a `NAME.stderr` with cim's message;
simc's must name the same source line.  Where cim gets a program wrong, its
first line says the expected output is written by hand, and the script leaves
it alone.

Each directory in `tests/modules` holds modules, compiled in the order its
`modules` file gives, and `main.sim`, which must print `main.expected`.

Each program in `tests/errors` must fail to compile: its first line,
`! error on line N: TEXT;`, gives the line and part of the message.

`SIMULA_GC_STRESS=1 cargo test` runs the same tests collecting before every
allocation.

`SIMC_BACKEND=gccjit cargo test -p simc --features simc/gccjit` runs them
all through the libgccjit backend.

With `CC` naming a cross compiler and `SIMC_TEST_RUNNER` an emulator to run
the programs under, the same tests check another target; see
[docs/porting.md](docs/porting.md).

## References

- **SIMULA Standard**, as defined by the SIMULA Standards Group, 1986: the
  language simc follows.
  <https://portablesimula.github.io/github.io/doc/SimulaStandard86/>
- **SIMULA 67 Common Base Language** by Ole-Johan Dahl, Bjørn Myhrhaug and
  Kristen Nygaard, Norwegian Computing Center, 1970: the language before the
  Standard.
  <https://web.archive.org/web/20200929104451/http://simula67.at.ifi.uio.no/Standard-70/Simula-1970-NR-22.pdf>
- **SIMULA Implementation Guide** by Ole-Johan Dahl and Bjørn Myhrhaug,
  Norwegian Computing Center publication S 47, 1969, revised 1973: a
  compiler and run-time system for SIMULA 67, the run-time system described
  in SIMULA itself.
  <https://www.mn.uio.no/english/services/it/simula/compilers/simula-impl-guide-1973.pdf>
- **Portable Simula TestBatch**, the self-checking programs Simula a.s. used
  to test its compilers, run by `tests/testbatch`.
  <https://github.com/portablesimula/TestBatch>
- **Simula** by Rochus Keller: a SIMULA 67 parser, IDE and compiler, with a
  collection of SIMULA programs, among them DEMOS, and a grammar of the
  language.
  <https://github.com/rochus-keller/Simula>

## Licence

simula-rs is free software under the GNU General Public License, version 2 or
(at your option) any later version; see [COPYING](COPYING).  The runtime in
`runtime/` carries an exception that lets programs compiled with simc be
distributed under any terms; see [runtime/EXCEPTION](runtime/EXCEPTION).
