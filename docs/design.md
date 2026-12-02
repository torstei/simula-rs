# simula-rs: design

A compiler for Simula 67 (the 1986 standard), written in Rust, producing native
code through C or libgccjit, with calling Simula code from C designed in from
the start.

## Goals

- **Readable compiler, readable output.**  One C function per Simula procedure
  and class body, one struct per class, `#line` directives so debuggers step
  through the Simula source.  No single giant `main` with a dispatch switch.
- **Native calls.**  Simula procedures are ordinary functions with an ordinary
  calling convention, so C can call them directly and they can call C.
- **C interop both ways.**  Importing C procedures, exporting Simula procedures
  and classes to C with generated headers, procedure values usable as C
  callbacks, and embedding compiled Simula modules in C programs.
- **Two backends from one intermediate form.**  C text first, libgccjit second;
  LLVM possible later.
- **Standard Simula.**  Where cim and the standard disagree, the standard wins;
  cim is a reference to compare output against, not a specification.

Non-goals for now: threads in Simula programs, a bytecode VM, a REPL (libgccjit
in-process compilation would make one possible later).

## Why the hard parts are hard

Simula has features C cannot express directly, and they decide the design:

1. **Coroutines with their own stacks.**  `detach`, `resume` and `call` may
   happen deep inside procedure calls made from a class body; the whole chain
   of calls is suspended and later resumed where it left off.
2. **Frames that outlive calls.**  Detached objects and call-by-name thunks keep
   activation records alive after the call that created them.
3. **Non-local `goto`.**  A jump may leave nested procedures, go to a label in
   an enclosing block, or leave a class body.
4. **Call by name** needs thunks: closures over their environment.
5. **Prefixed classes and `inner`.**  A class body runs its prefixes' bodies
   around its own, possibly several levels deep.
6. **Garbage collection** must see every reference, including those in
   suspended coroutines.

cim solves 1-3 by keeping every frame on the heap and turning the program into
one state machine, so nothing important ever lives on the C stack.  That is
portable, but it rules out native calls and makes calling Simula from C a
matter of re-entering `main`.

## Approach

### Native calls, one stack per coroutine

Each procedure and each class body is a native function.  Objects that may
detach run on their own small stack (`mmap`ed with a guard page), and
`detach`/`resume` switch stacks.  The compiler marks a class `may_detach` when
its body, its prefix chain, or anything it can call contains `detach`,
`resume` or `call` -- in particular everything prefixed by SIMULATION's
`Process`.  Record-like objects pay nothing.

Because C frames live on the same stack as the Simula frames around them, a C
library calling back into Simula is a plain function call, and if the callback
resumes another component, the C frames beneath it are suspended with the rest.

Each system head -- the program, a block declaring classes, a prefixed block
-- has a record of its quasi-parallel system: the resumed object operating
and where its main component continues.  A block keeps it in its frame, a
prefixed block in its object's header, both made on first use.  An object
belongs to the system of the block that directly contains its class
declaration, which the constructor passes on: a block's frame is known to be
a head, while an object of a class such as SIMULATION is one only when it is
a prefixed block, which the class descriptor says.  So a process whose body
runs a simulation of its own stays resumed in the outer system while the
inner one runs inside it.  An object local to a procedure body or another
class object is an independent component, in no system: it may be called,
and resuming it is an error.  The classes of a separately compiled module
belong to the program's system wherever the external declaration stands,
since they have no static link to it.

### Frames on the heap only when needed

Escape analysis puts a frame on the heap when something can outlive the call:
a thunk capturing it, a local class, or code that may detach.  All other
frames are native locals.  Access to enclosing scopes goes through an explicit
static link.

### Non-local `goto` by unwinding

Local jumps are C `goto`s.  A label that a jump can reach from an inner
procedure or from inside an object becomes an *unwind point* (`setjmp` on
block entry, `longjmp` on the jump), as exceptions are usually implemented.  A
jump out of a detached object terminates it, as the language defines.

### Virtual labels and switches

A virtual part may specify labels and switches as well as procedures
(Standard 5.5.3; Common Base Language 2.2.3).  They use the same machinery
as virtual procedures: a slot in the class's vtable, bound to the innermost
matching attribute of the object's class.  A switch match is its switch
function, which takes the subscript.  A label match is a small function that
returns the label's value in the object.  A name that denotes a match, or
the virtual itself, is a `VirtualCall` returning a label, so a `goto` to it
always unwinds.  A virtual label or switch cannot be accessed remotely.  A
virtual switch, or a switch matching one, can be passed as a switch
parameter: the closure binds the slot of the object, as for a virtual
procedure, so the callee reaches the match of the object's class.

The bodies of the prefix levels of an object are one block.  The Common Base
Language defines the concatenated body as the prefix's initial part, then the
main part, then the prefix's final part, and a `goto` leads to "the label in
the operating block instance" (9.2.4).  So a `goto` from the body of a level
may reach a label of a later level, whose body has not started, and then
continues from that label to the end of that level's body, and after that
with what follows `inner` in the earlier levels.  The levels are separate
functions here, nested through `inner`, so the jump takes more than a
`longjmp`:

- A label value is the object, as for any class body, and a code made of the
  label's index and the prefix level of its body.  Index 0 is the *inner
  point* of the body, where it runs the next level's body; labels start at
  1.  Each unwind record carries the level as well as the frame, because
  all levels of an object share the frame.
- `sim_goto` looks for the record of that frame and level.  Without one, it
  looks for the innermost record of the frame: if its level is lower than the
  label's, it records the label as the *entry* of the object and unwinds to
  that record at index 0, the inner point.
- Each body of a class that has an unwind point calls `sim_enter` at its
  start.  While an entry is pending for the object, a body at a lower
  level skips to its inner point, and the body at the entry's level
  continues at the label.  Every level before one with labels has an unwind
  point, so there is a record at the innermost running level to unwind to.
- A `goto` to a label of an earlier level, which is running, unwinds to it
  as usual; reaching its end again runs the later levels' bodies again from
  their start, as the one block would.

A prefixed block is an anonymous subclass, and its labels and switches
match the virtuals of its prefix in the same way.

Three sources agree on the shape of a label value.  The Portable Simula
runtime's label has the block, a prefix level and the label's index within its
block (`RTS_LABEL`: `_SL`, `_PRFX`, `index`).  The original UNIVAC 1100
Simula is reported to have handled virtual procedures, labels and switches
uniformly through a virtual vector, as here; its implementation was not found.  The S-PORT sources
(github.com/portablesimula/S-PORT) have the same shape: a virtual vector
whose entries hold a procedure, a label address or a switch descriptor
(`virdes`), bound by `mkVlab`, `mkVpro` and `mkVswt`, and a label value
that is a block and a program address, so that a jump to a label of a later
prefix level continues there.  Its front end also passes a virtual switch as
a parameter.  Its own test of virtual switches, simtst54, did not compile
there ("switch element requiring thunk is not implemented").

**Switch subscripts outside the list.**  The Standard says "A value outside
this range causes a run time error" (designational expressions, chapter 3 of
the 1986 text), and so do cim, simc and the S-PORT runtime (`ENO_SWT_1`).  The Common Base Language does not say
and leaves switches to ALGOL 60, which, to the best of our knowledge, makes
such a `goto` a dummy statement.  TestBatch's simtst54, dated before the
Standard, relies on the dummy statement in three places, so it cannot pass
under the Standard's rule and is marked `fail` in `tests/testbatch/status`.
Its other parts, jumps into later levels and virtual switches and labels
at every level, are covered by `tests/programs/virtual-labels*.sim`, whose
expected output is cim's.

**Protection.**  A label or switch in a class body is a label or switch
attribute (5.6), and the protection part is within its scope, so `hidden` and
`protected` can name it.  Nothing in the Standard says that a match of a
virtual is protected as the virtual is; simc does so for procedures, labels
and switches alike.

### Classes as structs

Prefix fields come first.  A class descriptor holds the virtual procedure
table, the body function of each prefix level, the reference offsets for the
garbage collector, and the prefix chain indexed by depth, so `in`, `is` and
`qua` are constant-time tests.  `inner` calls the next level's body.

### Garbage collection

A non-moving mark-sweep collector of its own (`runtime/gc.c`), precise for
the heap and conservative for stacks.  Every block carries a header with its
kind and, for objects and frames, the reference offsets the class and frame
descriptors give; arrays are scanned by their element kind.  The stacks
scanned are the running one, the program's own, and those of components
reachable from what is marked, so an unreachable detached object is
collected with its stack.  Small blocks come from size classes in 64 KiB
chunks, large ones from mappings of their own; a table of chunks recognises
pointers found on stacks.  A collection runs when the bytes allocated since
the last one (each component's stack counted at 32 KiB) reach the larger of
4 MiB and the heap in use after it.  Never moving objects means C code may
hold plain pointers between calls into Simula, as long as they are also on a
stack or in an object.

### Separate compilation

Each compiled module has a versioned interface file (`.simi`) in a readable
text format, identified by a content hash rather than a timestamp.  This
avoids two cim problems met in practice: modules compiled within the same
second getting the same identity, and attribute files misstating object
layouts.

The interface holds the module's source and a header: the format, the
module's name, the hash, where its object file is, and the modules it was
compiled against with their hashes.  An importer checks the source again, in
a scope of its own, to know the module's classes and procedures; object
layouts therefore always agree with the module's own compilation, and only
the module's code is not generated again.  The symbols of a module's
classes and procedures carry the module's name as prefix, so they are the
same in every compilation that refers to them, and a module's top level has
no frame: its procedures and classes get no environment.  The hash covers
the source, the name, the imports' hashes and the compiler's version, so an
interface file is rewritten only when the module changes, and a module
compiled against an older version of another is found out.  Programs and
modules import with cim's `external class NAME;`, or with an external
identification, the Standard's string after the name: as in cim the path of
the module's file, or `"<NAME>"` for a module built into simc.  Built-in
modules have capitalised names inside simc, `Simenv` and `Sysenv`, which no
module compiled from a file has, being named after its file in lower case;
so a program's own module may have the same name, and their symbols
differ.

## Architecture

### The compiler (Rust)

A Cargo workspace:

| crate | contents |
|---|---|
| `simc-syntax` | lexer, hand-written recursive-descent parser, AST, source positions |
| `simc-sema` | scopes, class prefix chains, virtuals, qualification and type checking, parameter modes |
| `simc-sir` | the intermediate form below, the lowering from the checked AST, escape and `may_detach` analysis |
| `simc-backend-c` | C text generation |
| `simc-backend-gccjit` | libgccjit generation, through its own bindings of `libgccjit.h` (behind a Cargo feature) |
| `simc-interface` | reading and writing module interface files |
| `simc` | the driver: command line, invoking the C compiler or libgccjit, linking |

Diagnostics carry source spans from the start, so errors point at the
offending text.

### The runtime (C)

`libsimrt`, a small C library with the interface in `simrt.h` below.  It is
written in C rather than Rust so it is easy to embed in C programs and has no
Rust runtime to carry.  SIMSET and SIMULATION are written in Simula
(`runtime/library.sim`) and declared in a block enclosing any program that
names them, so their prefixed blocks may stand at any depth; their code
carries no line numbers of its own, so a run-time error in it names the
program's line that called it.  Activation statements call a procedure of
SIMULATION.  The file classes are a module written in Simula as well
(`runtime/environment.sim`), which every program and module imports
implicitly and which is compiled with every program; they keep an image and
a handle, and the reading, writing and editing are in C, as are the text
procedures.  Its code, too, carries no line numbers.  The handle knows the
kind of file, so that the item procedures shared by all kinds, calling
`inimage` or `outimage` when the image is used up, reach a printfile's
paging or a directfile's locations, which the handle keeps while the file
is open.  A directfile and a directbytefile read and write where the
images or bytes are in the file, without buffering, so that what other
programs write under lock is seen.  `sysin` and `sysout` are objects of
its classes, made at the start of the program, and two scopes around every
program and module stand for `inspect sysin do inspect sysout do`, so that a
module's `outtext` writes to the same `sysout` as the program's.
A second built-in module, `sysenv` (`runtime/sysenv.sim`), is imported only
by the programs naming it, as `"<sysenv>"`, and compiled with every program
like the environment.  It holds the command line and the environment variables in
objects of classes that only keep what they are given; the procedures
making them copy what the runtime gives, so tests can make their own.

## The intermediate form (SIR)

A lowered, typed module in which everything implicit in Simula is explicit:
frames, static links, thunks, the prefix chain, virtual calls, coroutine
operations and non-local jumps.  It is deliberately shaped like libgccjit's
model -- functions with typed locals, basic blocks, assignments, conditional
jumps and calls, not SSA -- so that both backends are close to one-to-one
translations.

```
Module
  name, interface hash
  imports       [ModuleRef]          -- from other modules' interface files
  classes       [ClassLayout]
  frames        [FrameLayout]        -- heap-allocated block/procedure frames
  functions     [Function]
  constants     [TextLiteral, RealConst, ...]
  exports       [ExportFn]           -- the C functions for what a module exports

Type  = Int | Real | Bool | Char | Text | Ref(ClassId) | Closure(Sig)
      | Label | Array(Type, dims) | FramePtr(FrameId) | Void

ClassLayout
  id, name, prefix: ClassId?, depth            -- depth in the prefix chain
  fields       [(name, Type, offset)]           -- prefix's fields first
  vtable       [(slot, FunctionId)]             -- virtual procedures
  bodies       [FunctionId]                     -- one per prefix level
  outer        FrameId?                         -- static link: where it was declared
  may_detach   Bool                             -- needs its own stack

FrameLayout                                     -- a block that must live on the heap
  id, fields [(name, Type)], outer FrameId?

Function
  id, name (for C: Bank__Customer__body), kind: Proc | ClassBody(level)
                                              | Thunk | Block | Main
  env     : FramePtr(...)?                      -- static link parameter
  params  [(name, Type, mode)]                  -- mode: Value | Ref | Name
  result  Type
  frame   Stack | Heap(FrameId)                 -- decided by escape analysis
  locals  [(name, Type)]
  blocks  [Block]                               -- entry is blocks[0]
  unwind  [LabelId]                             -- labels reachable by a jump
                                                --   from inner procedures

Block = label: [Instr] ; Terminator

Instr
  t := Const c | Op op t1 t2 | Unop op t | Convert(Type, t)
  t := LoadVar v | StoreVar v t                 -- locals and parameters
  t := FieldAddr(obj, ClassId, field)           -- explicit offsets
  t := Load addr | Store addr t
  t := Env(k)                                   -- follow the static link k levels
  t := Call f (env, args...)                    -- direct call
  t := CallVirtual (obj, slot, args...)         -- through the class descriptor
  t := CallClosure c (args...)                  -- formal procedures, thunks
  t := MakeClosure(f, env)                      -- procedure value or thunk
  t := New(ClassId, env, args...)               -- allocate, then run bodies
  t := Inner(obj, level)                        -- next level's body
  t := Is t ClassId | In t ClassId | Qua t ClassId
  t := Runtime "name" args...                   -- text, arrays, I/O, coroutines
  Line(file, line)                              -- for errors and debug info

Terminator
  Jump b | Branch t b1 b2 | Switch t [b...] | Return t?
  Goto(LabelId, frame)                          -- non-local: unwinds
  Unreachable
```

What lowering decides, so neither backend has to:

- **Frame placement**, by escape analysis.
- **Call by name**: each `name` argument becomes a generated thunk paired with
  the caller's frame.  The thunk gets the actual parameter's value or assigns
  to it, converting between the formal's type and the actual's, so the callee
  needs no knowledge of the actual.
- **Procedure and switch parameters**: an actual procedure or switch becomes a
  closure, its function paired with its environment, called with the
  signature its `is` clause gives.  A typed procedure standing for an
  untyped formal gets an adapter that drops the result.  A formal specified
  by its type alone (or, as in SIMULA 67, by `procedure` alone) has no
  parameters known where it is called: the call describes its actual
  parameters in an array -- each a thunk of its own type, an array, or a
  procedure -- and the procedure passed gets an adapter that checks them
  against its own formal parameters at run time, as the Standard requires
  of formal procedures (4.6).  Passed on to a formal with an `is` clause,
  such a closure gets an adapter the other way.
- **`inner` and prefixed blocks**: `New` calls the first level's body; each
  level calls `Inner` where the source has `inner`, or at its end.
- **Virtual procedures, labels and switches**: `CallVirtual` with a slot number.
- **Non-local jumps**: a jump to a label of the same function stays `Jump`,
  popping the unwind records of blocks it leaves.  A block activation whose
  labels are reached from other functions -- inner procedures, class bodies,
  switches, label parameters -- becomes an unwind point; it keeps its
  variables in its frame so that they survive the `longjmp`.  A switch is a
  function from the subscript to a label value.
- **Coroutine operations**: `detach`, `resume(x)` and `call(x)` become runtime
  calls; `may_detach` tells `New` whether the object gets its own stack.

### Example

```simula
begin
   class Counter(start); integer start;
   begin
      integer n;
      n := start;
      detach;
      while true do begin n := n + 1; detach end;
   end;
   ref(Counter) c;
   c :- new Counter(10);
   resume(c); resume(c);
   outint(c.n, 0); outimage;
end
```

lowers to

```
class Counter  depth 1  may_detach  fields (start: Int @16, n: Int @24)
               bodies [Counter_body_1]

function Counter_body_1 (self: Ref(Counter)) : Void   kind ClassBody(1)
  b0:  Line(t.sim, 5)
       t0 := FieldAddr(self, Counter, start) ; t1 := Load t0
       t2 := FieldAddr(self, Counter, n)     ; Store t2 t1
       Line(t.sim, 6)  Runtime "sim_detach" self
       Jump b1
  b1:  Line(t.sim, 7)
       t3 := Load t2 ; t4 := Op add t3 (Const 1) ; Store t2 t4
       Runtime "sim_detach" self
       Jump b1

function main () : Void   kind Main   frame Stack   locals (c: Ref(Counter))
  b0:  Line(t.sim, 10)  t0 := New(Counter, -, Const 10) ; StoreVar c t0
       Line(t.sim, 11)  Runtime "sim_resume" t0 ; Runtime "sim_resume" t0
       Line(t.sim, 12)  t1 := FieldAddr(t0, Counter, n) ; t2 := Load t1
                        Runtime "sim_outint" t2 (Const 0)
                        Runtime "sim_outimage"
       Return
```

`main`'s frame stays on the stack because nothing can capture it; the Counter
object is a coroutine with its own stack because its class may detach.

## The runtime interface (`simrt.h`)

```c
/* simrt.h -- run-time system for compiled Simula.  */

#include <stdint.h>
#include <stdbool.h>

typedef int64_t  sim_int;
typedef double   sim_real;
typedef uint8_t  sim_char;          /* a byte; texts hold UTF-8 as bytes */

/* ---- Objects and classes ------------------------------------------- */

typedef struct sim_class sim_class;
typedef struct sim_object
  {
    const sim_class *cls;
    uint32_t state;                 /* attached, detached, resumed, terminated */
    uint32_t gc_bits;
    struct sim_coroutine *co;       /* own stack, if the class may detach */
    struct sim_object *outer;       /* static link of the class declaration */
  }
sim_object;

struct sim_class
  {
    const char *name;
    const sim_class *prefix;
    uint32_t depth;                 /* length of the prefix chain */
    const sim_class **chain;        /* chain[d]: the prefix at depth d */
    uint32_t size;                  /* bytes, including the header */
    const uint32_t *ref_offsets;    /* where the references are */
    void (**vtable) (void);         /* virtual procedures by slot */
    void (**bodies) (sim_object *); /* one per prefix level */
    bool may_detach;
  };

sim_object *sim_new (const sim_class *cls, sim_object *outer); /* allocate */
void sim_run_bodies (sim_object *obj);                         /* run the body */
void sim_inner (sim_object *obj, uint32_t level);

bool sim_in (const sim_object *x, const sim_class *c);         /* x in c */
bool sim_is (const sim_object *x, const sim_class *c);
sim_object *sim_qua (sim_object *x, const sim_class *c);       /* error if not */

/* ---- Coroutines: one component per object that may detach ---------- */

void sim_detach (sim_object *self);
void sim_resume (sim_object *x);
void sim_call (sim_object *x);
sim_object *sim_current (void);     /* the component now running */

/* ---- Text: a reference to part of a text object ---------------------- */

typedef struct sim_textobj sim_textobj;
typedef struct { sim_textobj *obj; uint32_t start, length, pos; } sim_text;

sim_text sim_blanks (sim_int n);
sim_text sim_copy (sim_text t);
sim_text sim_concat (sim_text a, sim_text b);
sim_text sim_sub (sim_text t, sim_int start, sim_int len);
sim_char sim_getchar (sim_text *t);
/* ... putchar, getint, putfix, strip, comparisons ... */

/* ---- Arrays ---------------------------------------------------------- */

typedef struct sim_array sim_array;  /* header with bounds per dimension */
sim_array *sim_array_new (uint32_t elem_size, bool refs, int dims,
                          const sim_int *lower, const sim_int *upper);
void *sim_array_elem (sim_array *a, const sim_int *index);  /* checked */

/* ---- Procedures as values, and call by name -------------------------- */

typedef struct { void *fn; void *env; } sim_closure;
typedef struct { void (*fn) (void); void *env; } sim_name;  /* T fn (env, op, T) */

/* ---- Non-local jumps -------------------------------------------------- */

typedef struct { void *frame; int index; } sim_label;  /* index: level << 16 | label */
typedef struct sim_unwind sim_unwind;     /* frame, level, jmp_buf, previous */
void sim_unwind_push (sim_unwind *u, void *frame, int level);
void sim_unwind_pop (sim_unwind *u);
_Noreturn void sim_goto (sim_label l);    /* longjmp to the record of l's frame and level */
int sim_label_index (void);               /* after the longjmp: which label */
int sim_enter (void *obj, int level);     /* at a class body's start: 0, or 1 + label to enter */

/* ---- Memory ---------------------------------------------------------- */

void *sim_alloc (uint32_t size, const uint32_t *ref_offsets);  /* zeroed */

/* References held by C code across Simula execution.  */
typedef struct sim_handle *sim_handle;
sim_handle sim_handle_new (sim_object *x);
sim_object *sim_handle_get (sim_handle h);
void sim_handle_free (sim_handle h);

/* ---- Errors ----------------------------------------------------------- */

_Noreturn void sim_error (const char *fmt, ...);  /* with Simula file:line */

/* ---- Starting up ------------------------------------------------------- */

void sim_init (int argc, char **argv);
int sim_main (void (*main_block) (void));         /* runs the program as the
                                                     main component */
```

- **Components.**  Simula's rules for attached, detached, resumed and
  terminated objects, and the operating chain `detach` returns along, are
  implemented once in the runtime with stack switching beneath them.  A
  class may detach when `detach` applies to an object of a class in its
  prefix chain; objects of other classes run their bodies on the caller's
  stack, and `resume` or `call` from them suspends the chain they are part
  of.  The program is one quasi-parallel system, whose main component is
  whatever runs when no resumed object does.  The stack switching itself is a
  few dozen lines of assembly per CPU; [porting.md](porting.md) gives the
  contract.
- **Line information.**  Each statement stores its line in `sim_pos`, and
  each procedure its source file; procedures restore their caller's position
  on return, so run-time errors name the file and line being executed, also
  in separately compiled modules.  The environment's code sets neither, so
  errors in it name the statement that called it.

## Calling between C and Simula

An `export` marker on a top-level procedure or class of a module makes the
compiler write a header with C types, and a C function for each export that
converts C's values to Simula's and calls the compiled code:

```c
/* bank.h -- generated */
long       bank_count_customers (void);
void       bank_report (const char *title);          /* texts as C strings */
sim_handle bank_customer_new (double arrived);        /* objects as handles */
double     bank_customer_waited (sim_handle self);    /* procedure attributes */
```

The names have one underscore where the compiled code's have two, so they
cannot clash with them.  A handle is an entry in a list the collector marks,
so an object C holds stays alive until `sim_handle_free`.  Exported
procedures are plain C functions running on the current stack, which
`sim_start` records as the main stack's top for the collector, as `sim_main`
does for a Simula program; Simula code reached from C may detach and resume
objects, whose stacks are their own.

C calls back into Simula through procedure parameters of external C
procedures, with cim's `cim-callback.h`: the closure C receives is of a
generated adapter that takes its parameters from the array `cim_call` fills
from its format string, so C needs no knowledge of Simula's calling
convention.  A `cim_callback` keeps its procedure's environment alive for the
collector, and the frames enclosing a procedure passed to C are put on the
heap, since C may call it after the call has returned.

A runtime -- the stacks, heap, handles and callbacks of one Simula program --
is a `struct sim_runtime`, and the thread-local `sim_rt` points to the one a
thread works in.  A process may have several, on different threads at the same
time, sharing nothing: each has its own collector, and no reference crosses
from one to another, so a handle or callback is checked to belong to the
runtime in use.  `sim_start` makes a runtime and enters it on the calling
thread, recording that thread's stack top for the collector; `sim_runtime_leave`
and `sim_runtime_enter` hand it to another thread, one at a time.  Inside a
runtime Simula is single-threaded: a callback arriving on a thread that works
in no runtime must be handed over to one that does, as a copy of its
arguments.

A run-time error prints its message, with the position, and ends the process,
unless the runtime is on a thread other than the process's main one: then it
keeps the message in the runtime and ends that thread with `pthread_exit`,
which unwinds through
coroutine stacks and generated code alike, and whoever started the thread reads
the message with `sim_runtime_error` and frees the runtime with
`sim_runtime_free`.  The failed runtime is not entered again, and is freed
without Simula's shutdown, so the state the error left it in does not matter.

Type mapping: `integer` as `sim_int`, `real` and `long real` as `sim_real`,
`boolean` as `bool`, `character` as `sim_char`, `text` as `sim_text` (with
conversion helpers to and from C strings), `ref(C)` as `sim_handle` across the
boundary and `sim_object *` inside it.

### Looking up classes and procedures by name at run time

The generated header is static: C must know at its own compile time what a
module offers.  A host that learns the names later -- a Perl or Python
module, a server loading Simula code it was not built with -- needs to find
classes, procedures and attributes by name, and to call and assign through
them with values whose types it only learns from the description.  This makes
what the runtime already has usable from C, and adds what it does not have:
`sim_class` stays the identity of a class, `sim_callarg` the way values are
passed, and handles and the entered runtime work as they do for the static
functions.  The aim is that C can control, use and embed Simula through the
runtime's interface; it does not mean that a Simula procedure becomes a C
function, which only the static header does, for what a module exports.

**What is new.**  The runtime knows a class's name, prefix chain, size and
where its references are.  It does not know the names of attributes,
procedures, virtuals or parameters, their types, where a value attribute
lives in the object, or how to call a compiled procedure whose parameter list
is known only at run time.  C cannot make such a call itself: a compiled
procedure is a C function with a typed signature, and `sim_text` is passed by
value.  So the compiler emits, per module, the names, types and offsets, and a
few small *thunks*, each of which unpacks an array of `sim_callarg` and makes
the typed call, as the adapters for procedure parameters of external C
procedures do in the other direction.  A thunk takes the function to call as a
parameter, so all procedures with the same parameter and result kinds share
one.

**What is described.**  Every module describes everything at its top level:
each class and procedure, and each class's variables, procedures and virtual
procedures.  `export` is not a condition; it only decides which items also get
typed C functions in the static header.  An author does not have to mark code
as callable from C for a dynamic host to find it, as the compiler does not need
a mark to link Simula modules to each other.  A private thing is `hidden` or
`protected`, which the descriptors record and lookup honours unless asked not
to.  Types and parameter modes are described as they are in Simula, arrays,
labels, procedure parameters and parameters by name included.  Which of them the
calls below can pass is a property of those calls, not of the type: a procedure
whose parameters they cannot pass yet has no thunk (`thunk` is `NULL`), and
calling it is an error naming the parameter and its type, as reading such an
attribute is.  What the calls learn to pass later, such as arrays made from C,
needs no change to the descriptors.

**Descriptors.**  A module defines a constant `MODULE__module`
(`bank__module`), a `sim_module`: its name, a format version and tables of its
top-level classes and procedures.  The tables are plain data, shared by every
runtime in the process.  The format is the runtime's own, as `sim_class` is:
the compiler writes it for the runtime it is linked with, and `version` only
makes a mismatch an error instead of a misreading.  `sim_class` itself does
not change and does not point to the tables, which point to it: a pointer from
every class descriptor would make every class in use keep all its methods
linked.

```c
/* The Simula type of a value, whether or not the calls below can pass it yet.  */
enum { SIM_X_VOID, SIM_X_INT, SIM_X_REAL, SIM_X_BOOL, SIM_X_CHAR, SIM_X_TEXT,
       SIM_X_REF,        /* cls: the class */
       SIM_X_ARRAY,      /* elem: the element type; dims */
       SIM_X_LABEL,
       SIM_X_PROCEDURE   /* sig: its parameters and result */
};
typedef struct sim_xtype {
  uint8_t kind;
  uint8_t dims;                         /* of an array */
  const sim_class *cls;                 /* of a reference */
  const struct sim_xtype *elem;         /* of an array */
  const struct sim_xproc *sig;          /* of a procedure parameter: no fn */
} sim_xtype;

/* How a parameter is passed, apart from its type.  */
enum { SIM_X_VALUE, SIM_X_REFERENCE, SIM_X_NAME };
typedef struct { const char *name; sim_xtype type; uint8_t mode; } sim_xparam;

enum { SIM_X_HIDDEN = 1, SIM_X_PROTECTED = 2 };

typedef struct sim_xproc {              /* a procedure, constructor or method */
  const char *name;                     /* "square"; "new" for a constructor */
  uint32_t flags;
  uint32_t nparams;                     /* a method's object is not among them */
  const sim_xparam *params;
  sim_xtype result;
  const sim_class *cls;                 /* of a method: where it is declared */
  void (*fn) (void);                    /* the compiled procedure; NULL for a virtual */
  int32_t slot;                         /* of a virtual procedure; -1 otherwise */
  void (*thunk) (void (*fn) (void), void *self, sim_callarg *args, sim_callarg *result);
                                        /* NULL if not callable */
} sim_xproc;

typedef struct { const char *name; uint32_t flags; sim_xtype type; uint32_t offset; } sim_xattr;

typedef struct sim_xclass {
  const sim_class *cls;                 /* its name and prefix are there */
  const sim_xproc *ctor;                /* NULL if a parameter is not passable */
  uint32_t nmethods; const sim_xproc *methods;   /* declared here, and virtuals */
  uint32_t nattrs;   const sim_xattr *attrs;     /* declared here */
} sim_xclass;

typedef struct {
  uint32_t version;
  const char *name;
  uint32_t nprocs;   const sim_xproc *procs;
  uint32_t nclasses; const sim_xclass *classes;
} sim_module;
```

An attribute is read and assigned at its `offset` in the object's struct,
which the module that made the object laid out and described in the same
compilation, so the two cannot disagree.  A virtual is called through the
object's class, as the static functions do.  Each module's tables are placed
in sections of their own, so that a linker run with `--gc-sections` drops
those of a module no host adds, with their thunks and
the procedures only they reach; modules are compiled and linked that way.  A
module that is named keeps all its procedures linked, whether or not a host
calls them.

**Modules a runtime knows.**  A runtime finds classes and procedures among
the modules its *provider* gives it, and it has none that its provider does not:
the environment's tables are linked only when the host's modules include
`Simenv__module`.  The system classes SIMSET and SIMULATION are declared in each
program's outermost block, not at the top level of a module, and are not
described.  The host names the `MODULE__module` that the header simc writes for
a module declares (written for every module, whether or not it exports
anything), or one it found with `dlsym` in a library it loaded.  Two runtimes in
a process may know different modules.

A provider is a function returning the i-th module, or `NULL` past the last,
and a context pointer; the runtime reads through it, from the threads that use
the runtime, and takes the modules in the order it gives them.  Where two
modules declare the same name it is an error to use it unqualified; a
provider that supplies incompatible modules of one name is the caller's to
avoid, by not supplying them.  A runtime `sim_start` makes has the *registry*
as its provider, a process-wide, append-only list that a module joins by calling `sim_register_module`, which also checks the format
version.  `simc -c --register` makes the module's object do that when it is
loaded: a constructor in the C backend, and in the libgccjit backend (which has
no constructor attribute) a pointer to a function in `.init_array`.
`simc -shared` builds a module as a shared object, registering and
position-independent, and writes its interface naming the object as that
shared object, which a program importing the module links in place of an object
file (found beside the interface if it has been moved).  A shared
object built from such a module is in the registry once loaded, with `dlopen`
or at start-up, and every runtime started afterwards, on any thread, or still
running, finds its names.  Anything else is a provider the host writes: a
fixed list (`sim_modules_array`), the registry without some of its modules, or
one that loads a shared object when its names are asked for.

The registry is an option and not what a module does by default, because a
constructor refers to the description, which refers to every procedure it
describes, and so keeps them all linked in a program that links the module
statically.  Modules are never removed from the registry: a shared object that
registered must stay loaded.

```c
typedef struct sim_module_provider {
  const sim_module *(*nth) (void *ctx, unsigned i);   /* NULL past the end */
  void *ctx;
} sim_module_provider;

bool sim_register_module (const sim_module *m);        /* the registry */
sim_module_provider sim_default_modules (void);        /* the registry as a provider */
sim_module_provider sim_modules_array (const sim_module *const *modules);  /* NULL-terminated */
sim_runtime *sim_start_with (int argc, char **argv, sim_module_provider provider);
```

**The C interface**, in `sim-lookup.h`, which `simc --write-headers` writes as
it does `cim-callback.h`.  It is reflection bound to a runtime: every call takes
the runtime, which must be the one the thread has entered (so that a handle or
class of another is an error), and what it returns belongs to it.

```c
/* A value passed or returned, tagged so that it can be checked against the
   description: the kinds of sim_xtype.  */
typedef struct {
  uint8_t kind;
  union { sim_int i; sim_real r; bool b; sim_char c;
          const char *t;       /* in: copied into a new text; out: a new C
                                  string, the caller's to free, NULL for notext */
          sim_handle h; };     /* in: none if NULL; out: a new handle, the
                                  caller's to free */
} sim_value;
sim_value sim_int_value (sim_int), sim_real_value (sim_real), sim_bool_value (bool),
          sim_char_value (sim_char), sim_text_value (const char *), sim_ref_value (sim_handle);

const sim_xclass *sim_find_class (sim_runtime *rt, const char *name);
const sim_xproc  *sim_find_proc  (sim_runtime *rt, const char *name);
const sim_xproc  *sim_find_method (sim_runtime *rt, const sim_xclass *c, const char *name, unsigned allow);
const sim_xattr  *sim_find_attr   (sim_runtime *rt, const sim_xclass *c, const char *name, unsigned allow);
/* allow: SIM_X_HIDDEN, SIM_X_PROTECTED, or both, to find those too; 0 finds
   only what Simula's own rules would let a program outside the class use.  */

sim_handle sim_create_instance (sim_runtime *rt, const sim_xclass *c, const sim_value *args, unsigned n);
sim_value  sim_call_method (sim_runtime *rt, sim_handle obj, const sim_xproc *m, const sim_value *args, unsigned n);
sim_value  sim_call_proc   (sim_runtime *rt, const sim_xproc *p, const sim_value *args, unsigned n);
sim_value  sim_get_attr (sim_runtime *rt, sim_handle obj, const sim_xattr *a);
void       sim_set_attr (sim_runtime *rt, sim_handle obj, const sim_xattr *a, sim_value v);
/* The description of an object's class, among the runtime's modules.  */
const sim_xclass *sim_class_of (sim_runtime *rt, sim_handle obj);
```

A host then finds a class, makes the objects it needs, and calls:

```c
const sim_xclass *c  = sim_find_class (rt, "AClassName");
const sim_xclass *pc = sim_find_class (rt, "ClassUsedAsParameter");
sim_handle param = sim_create_instance (rt, pc, NULL, 0);
sim_handle obj   = sim_create_instance (rt, c, (sim_value[]) { sim_int_value (7) }, 1);
sim_value r = sim_call_method (rt, obj, sim_find_method (rt, c, "doIt", 0),
                               (sim_value[]) { sim_ref_value (param) }, 1);
```

The arguments are checked against the description: their number, and each one's
kind (a handle must hold an object of the parameter's class, `sim_in`).  A
mismatch is an error naming the procedure and the parameter, not undefined
behaviour.  Primitives (integer, real, boolean, character, text), objects and
arrays of the primitives that are not text are passed; for now, no other types and
no parameters by name.  A class's constructor takes the parameters of its
prefixes first, as `new` does.  A text attribute is assigned by reference to a
new text made from the C string (`:-`); C has no text of its own to copy into.

Attributes and methods are found in the class's own table and then through the
prefix, which `cls` gives; a method found in a prefix is bound at the level that
declares it, as a Simula expression qualified by that class would, and a virtual
is bound by the object's class.  The descriptors themselves belong to no
runtime; the handles, and the objects behind them, do.

Names are found without regard to case, as in Simula.

**Argument lists and results.**  A `sim_value` is a C struct, which a caller such
as Simula through an external C procedure cannot build, and a text in a result is
a string the caller must free.  `sim_arglist` and `sim_result` are opaque,
owned by the caller and independent of any runtime: values are added to a list
with `sim_arglist_int`, `_real`, `_bool`, `_char`, `_text` (copied) and `_ref`,
and read from a result with the accessors of the kind the call returns, reading
another kind being an error.  `sim_create_instance_with`, `sim_call_method_with`,
`sim_call_proc_with`, `sim_get_attr_with` and `sim_set_attr_with` take and fill
them, so nothing needs to be staged between calls, and a host that keeps its
runtime on a thread of its own builds and reads them on its own thread and
hands only pointers over.  A text in a result belongs to it until it is filled
in again; a handle in it is the caller's to free in the runtime, once.

**Arrays** are passed as plain data, in the same way as the other values: the
element type (integer, real, boolean or character), the dimensions and bounds,
and a pointer to the caller's elements row by row, which `make_array` copies into
a Simula array of the runtime.  A parameter by reference, the default for an
array, is copied back after the call, so the caller sees what the procedure did,
while a `value` parameter leaves it alone.  The data and the bounds must stay
valid until the call returns, which a host that waits for the call on another
thread guarantees by waiting.  An array attribute is read into a `sim_result`,
which keeps its own copy of the elements and bounds, and assigned a new Simula
array made from the caller's elements.  Arrays of texts and of objects are
described but not passed, and an array cannot be a procedure's result.  What a
host cannot do with this is share an array with the runtime and change it from
both sides between calls; that needs runtime-owned arrays, with creators and
accessors on handles, for later.

**Not included**: classes and procedures declared inside others (they have no
name outside), module-level variables, and declaring new classes at run time.
Arrays of texts and of objects, and procedure and name parameters, are found but
not passed.

**Size** was measured with a prototype that wrote the tables and a thunk per
procedure for every module, the environment's included.  Linked without
sections the tables cost a hello-world program 45% (100.6 to 145.7 KB
stripped), and a module's object file 14 to 51%; linked as above, programs that
name no module's tables are byte for byte the same size as without them, and
the same flags shrink hello world to 31 KB.  Naming a module's tables keeps
it whole: 28.7 KB more for the settools module.

## Backends

Both backends translate SIR one-to-one:

| SIR | C text | libgccjit |
|---|---|---|
| class layout | `struct Counter { sim_object h; sim_int start, n; }` | `gcc_jit_context_new_struct_type` |
| function | C function, `env` as first parameter | `gcc_jit_context_new_function` |
| locals | C locals | `gcc_jit_function_new_local` |
| block | label in the function | `gcc_jit_function_new_block` |
| `Jump` / `Branch` / `Switch` | `goto`, `if`, `switch` | `gcc_jit_block_end_with_jump` / `_conditional` / `_switch` |
| `FieldAddr` / `Load` / `Store` | `&self->n`, `*p`, `*p = v` | `gcc_jit_rvalue_dereference_field`, assignment |
| `Runtime "sim_x"` | call to the `simrt.h` function | imported function (`GCC_JIT_FUNCTION_IMPORTED`) |
| `Line(f, n)` | `#line n "f"` | `gcc_jit_context_new_location` on each statement |
| unwind points | `setjmp`, `sim_unwind_push` | the same calls; `setjmp` declared `returns_twice` |

The counter's body in C:

```c
#line 4 "t.sim"
void Counter__body_1 (sim_object *self_)
{
  struct Counter *self = (struct Counter *) self_;
#line 5 "t.sim"
  self->n = self->start;
#line 6 "t.sim"
  sim_detach (self_);
  for (;;)
    {
#line 7 "t.sim"
      self->n = self->n + 1;
      sim_detach (self_);
    }
}
```

The C backend comes first because readable output is invaluable while the
compiler itself is buggy.  The libgccjit backend then gives the same GCC code
quality with real debug information, no text step, and in-process compilation.

libgccjit is stricter than C, so its backend does by hand what C does
implicitly: it converts values as C's assignment and arithmetic conversions
would, turns conditional values into blocks and struct values into
temporaries, and computes the offsets of references in each struct for the
collector from the struct's layout under the C ABI, since libgccjit has no
`offsetof`.  The runtime's interface comes from `simrt.h` itself: the build
reads every prototype in it, and measures the runtime structs the generated
code shares with a probe compiled by the C compiler, so neither can drift
from the header.  The runtime is C either way, compiled and linked by the C
compiler.
LLVM remains possible if precise garbage collection through stack maps or the
LLVM tools become worth the dependency.

## Testing

- **Differential testing against cim**: the same program compiled by both, the
  outputs compared.  cim's examples, the test programs of
  [simula-libs](https://github.com/torstei/simula-libs) (settools, utilities,
  windowtools) serve as regression tests.
- **Conformance to the SIMULA Standard**: the Portable Simula TestBatch,
  self-checking programs from Simula a.s., fetched at a pinned commit and
  checked against `tests/testbatch/SHA256SUMS` before running.
  `tests/testbatch/status` marks each program `pass`, `fail` or `ignore`,
  with the sections of the standard it exercises and, unless it passes,
  why not.  A program marked `pass` that fails fails the build, as does one
  marked `fail` that passes, so the record stays true as fixes land.
  `tests/testbatch/fixtures` holds what programs need besides themselves:
  input files, standard input, and, for programs that judge no result of
  their own, the output cim gives.  It also holds the adaptation the
  TestBatch asks for in the lines it marks NOTE, as edits by position, and
  for a program that fails, the error lines it must print, so that its
  other checks still count.
- **Random program generation** compared against cim, aimed at coroutines,
  non-local jumps and garbage collection, where subtle bugs live.
- **Unit tests** for the parser and checker in Rust, and golden SIR dumps for
  the lowering.

## Plan

1. **First subset**: expressions, blocks, procedures with value and reference
   parameters, classes, `ref`, `text` and output.  Simple programs give the
   same output as under cim.
2. Virtual procedures, `inner`, `inspect`, `qua` / `in` / `is`, arrays.
3. Call by name, `goto`, switches.
4. Coroutines: `detach`, `resume` and `call` on their own stacks; SIMSET and
   SIMULATION written in Simula.
5. Separate compilation; exporting to and importing from C.
6. The libgccjit backend.
7. [simula-libs](https://github.com/torstei/simula-libs) on the new compiler:
   windowtools' C core exists, and event delivery becomes plain callbacks.

Step 4 and getting `goto` right in every case are the hard parts; the rest is
well-trodden compiler work.

## Licences

The compiler is GPL-2.0-or-later.  The runtime is GPL-2.0-or-later with the
libgcc linking exception (`runtime/EXCEPTION`), and the C that simc generates
is not covered by the GPL, so compiled programs can carry any licence.

## Open questions

- **Stack switching**: hand-written assembly for x86-64 and ARM64 (about 30
  lines each) or a small library such as minicoro.
- **Name**: `simula-rs` is a working name.

## Prior art

- **GNU cim** (University of Oslo, last release 5.1 in 2014): compiles via C
  with all frames on the heap and one dispatch function per module.
- **Portable Simula Revisited** by Øystein Myhre Andersen: a compiler written in
  Java that produces JVM class files.
  <https://portablesimula.github.io/github.io/>
- **libgccjit tutorial**, which builds a toy language in a few hundred lines:
  <https://gcc.gnu.org/onlinedocs/jit/intro/tutorial01.html>
