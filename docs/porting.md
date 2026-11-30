# Porting the coroutine stack switching

Simula objects that may detach (see *Native calls, one stack per coroutine* in
[design.md](design.md)) run on stacks of their own.  Everything about that is
portable C in `runtime/simrt.c` except one thing: suspending the computation
on one stack and continuing the one on another.  That takes a few dozen
lines of assembly per CPU and calling convention.  This document says exactly
what those lines must do, so that a port is a matter of reading your ABI
document and filling in a table.

Supported now:

| file | CPU | ABI | systems |
|---|---|---|---|
| `runtime/switch-x86_64.S` | x86-64 | System V | Linux, the BSDs, macOS |
| `runtime/switch-aarch64.S` | AArch64 | AAPCS64 | Linux, the BSDs, macOS |

## The contract

A port provides two functions with C linkage, plus a trampoline that only
they refer to.

### `void sim_ctx_switch (void **save, void *to)`

1. Save every register the calling convention says a called function must
   preserve (*callee-saved*, *non-volatile*), and the return address, on the
   current stack.
2. Store the resulting stack pointer in `*save`.
3. Load `to` into the stack pointer.  `to` is a value an earlier call stored
   through `save`, or a value `sim_ctx_init` returned.
4. Restore the registers saved in that context and return to its return
   address.

Seen from C, the call returns only when some later `sim_ctx_switch`
continues this context again, with the callee-saved registers as they were.
The runtime never looks inside a saved context; the stack pointer is an
opaque token, so the layout is the port's own choice.  Writing it down in a
comment at the top of the file, as the existing ports do, keeps
`sim_ctx_init` and `sim_ctx_switch` easy to check against each other.

Caller-saved (*volatile*, *scratch*) registers need not be saved: the C
compiler already assumes the call clobbers them.

### `void *sim_ctx_init (void *top, void (*entry) (void *), void *arg)`

`top` is one past the highest address of a fresh stack (stacks grow down on
every supported CPU).  Build a context there that `sim_ctx_switch` can
continue, and return its stack pointer.  Continuing it must call
`entry (arg)` on the new stack, as an ordinary call would:

- the stack pointer aligned as the ABI requires at a call (16 bytes on both
  existing ports);
- `arg` in the first argument register;
- the callee-saved registers holding anything (zero is tidy);
- the frame pointer zero, so that debuggers and unwinders stop there.

`entry` never returns: it ends by switching to another context.  The
trampoline should still trap (`ud2`, `brk #0`) after the call, so that a bug
ends the program at once instead of running off into memory.

### The trampoline, `sim_ctx_start`

The existing ports make the initial context's return address point to a
small trampoline, and park `entry` and `arg` in two callee-saved registers.
The trampoline moves `arg` into the argument register and calls `entry`.
This keeps `sim_ctx_init` to a few stores, with the same restore path as any
other switch.

## Checklist for an ABI

Go through your ABI document for each item.

- **Callee-saved integer registers.**  x86-64 System V: `rbx`, `rbp`,
  `r12`-`r15`.  AAPCS64: `x19`-`x28`, `x29` (frame pointer).
- **Return address.**  On x86-64 it is on the stack already, pushed by the
  call.  On AArch64, RISC-V and most other RISC machines it is in a link
  register (`x30`, `ra`), which must be saved with the rest.
- **Callee-saved floating-point and vector registers.**  x86-64 System V:
  none.  AAPCS64: the low 64 bits of `v8`-`v15` (`d8`-`d15`).  Windows x64:
  all of `xmm6`-`xmm15`, 128 bits each.
- **Floating-point control state.**  Rounding modes and exception masks are
  preserved across calls by convention: x86-64 MXCSR and the x87 control
  word, AArch64 FPCR.  Save and restore it with the registers, and in
  `sim_ctx_init` copy the current value rather than inventing one.
- **Stack alignment.**  What the ABI requires at a call instruction, and
  therefore what the stack pointer must be when the trampoline calls
  `entry`.  On x86-64 the call pushes 8 bytes, so the trampoline must be
  entered with the stack pointer 16-byte aligned.
- **Red zone.**  Nothing to do: the switch is a real call, so the compiler
  keeps nothing below the stack pointer across it.
- **Shadow stacks and branch target checks** (Intel CET, ARM BTI/GCS).
  Returning into a different stack defeats a hardware shadow stack, so
  `switch.S` deliberately does not mark itself compatible
  (`.note.gnu.property`).  The linker then marks the whole program as not
  compatible, and the system runs it without them.  Pointer authentication of
  return addresses (AArch64 PAC) needs no handling: each function signs and
  checks its own return address against its own stack pointer, which the
  switch restores exactly.
- **Thread or stack bookkeeping kept by the system.**  Windows keeps stack
  limits in the thread information block (`gs:[8]`, `gs:[16]` on x64), and
  they must be switched with the stack, or the system's stack probes fail.
  POSIX systems keep no such state.

## Assembly conventions

`runtime/switch.S` is the file the driver compiles.  It defines the macros
the ports use and includes the right one:

- `FUNC(name)` / `END(name)` start and end a global, hidden function:
  `.type`, `.size` and `.hidden` on ELF, the leading underscore and
  `.private_extern` on Mach-O.
- `SYM(name)` is the symbol's name in the object file, for references such
  as the trampoline's address.

To add a port, write `runtime/switch-<cpu>.S` using those macros, add an
`#elif` for it in `switch.S`, and add the file to the `RUNTIME` list in
`crates/simc/src/main.rs`, which embeds the runtime in the compiler.  Keep
the `.cfi_*` directives: they let debuggers show backtraces through
`sim_ctx_switch`, and stop cleanly at the trampoline (`.cfi_undefined` on
the return address register).

## What else is system-specific

- **The collector** scans a suspended context's stack from its saved stack
  pointer up to the top of its stack, and the running stack from its
  current position; both assume stacks grow down.  Registers of suspended
  contexts are found because `sim_ctx_switch` pushed them; those of the
  running context because `__builtin_unwind_init` spills them.

- **Stacks** are mapped with `mmap`, with the lowest page made inaccessible
  by `mprotect` as a guard against overflow (`component_start` in
  `simrt.c`).  The size is 256 KiB unless `SIMULA_STACK_KB` says otherwise.
  A system without `mmap` needs another way to get page-aligned memory with a
  guard page.
- **Non-local `goto`** uses `setjmp` and `longjmp`, but never across stacks:
  a jump to a label in another context switches to that context first and
  makes the jump there (`goto_other_context` in `simrt.c`).  So the C
  library's `longjmp` checks (glibc's `__longjmp_chk` under
  `_FORTIFY_SOURCE`) are satisfied.

## Testing a port

`tests/programs/coroutines.sim` exercises the switching: generators,
components resuming each other, detaching deep inside recursive calls, jumps
out of a component, and floating-point values held in registers across
`detach`.  Run the whole suite with a cross compiler and an emulator:

```sh
CC=aarch64-linux-gnu-gcc \
SIMC_TEST_RUNNER='qemu-aarch64 -L /usr/aarch64-linux-gnu' \
cargo test
```

`CC` is the compiler `simc` uses for the generated C; `SIMC_TEST_RUNNER` is
put in front of each compiled program.  CI runs the AArch64 port this way.
Also try the coroutine test at several optimisation levels
(`simc -O 0`, `-O 2`, `-O 3`): a register the port forgets to save tends to
show up at only one of them.
