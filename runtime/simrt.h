/* simrt.h -- run-time system for compiled Simula.
   Copyright (C) 2026 Torstein Tauno Svendsen
   SPDX-License-Identifier: GPL-2.0-or-later WITH GCC-exception-2.0
   See EXCEPTION in this directory.  */

#ifndef SIMRT_H
#define SIMRT_H

#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>
#include <math.h>
#include <setjmp.h>

typedef int64_t sim_int;
typedef double sim_real;
typedef uint8_t sim_char;	/* a byte; texts hold UTF-8 as bytes */

/* ---- Objects and classes ------------------------------------------- */

typedef struct sim_class sim_class;

/* Ends a list of reference offsets.  */
#define SIM_REFS_END UINT32_MAX

enum sim_state
{
  SIM_ATTACHED,
  SIM_DETACHED,
  SIM_RESUMED,
  SIM_TERMINATED
};

typedef struct sim_object
{
  const sim_class *cls;
  uint32_t state;		/* enum sim_state */
  uint32_t gc_bits;
  void *outer;			/* static link: the frame or object the
				   class is declared in */
  union
  {
    struct sim_component *comp;	/* own stack, if the class may detach */
    struct sim_system *sys;	/* a prefixed block's quasi-parallel
				   system, once made */
  };
} sim_object;

struct sim_class
{
  const char *name;
  const sim_class *prefix;
  uint32_t depth;		/* length of the prefix chain */
  const sim_class *const *chain;	/* chain[d]: the prefix at depth d+1 */
  uint32_t size;		/* bytes, including the header */
  const uint32_t *ref_offsets;	/* where the references are, past the
				   header; SIM_REFS_END ends */
  void (*const *vtable) (void);	/* virtual procedures by slot */
  void (*const *bodies) (sim_object *);	/* one per prefix level */
  bool may_detach;
  bool block;			/* a prefixed block */
};

sim_object *sim_new (const sim_class *cls);	/* allocate */
/* Runs every level's body: on the caller's stack, or on the object's own
   stack if its class may detach, until it detaches or ends.  sys is the
   quasi-parallel system the object belongs to, if its class may detach:
   one sim_system or sim_block_system returned, or NULL for an independent
   component, local to a procedure body or class object.  */
void sim_run_bodies (sim_object *obj, void *sys);
void sim_inner (sim_object *obj, uint32_t level);	/* run level+1's body */

sim_object *sim_chk (void *x);	/* error if none */
bool sim_in (const void *x, const sim_class *c);	/* x in c */
bool sim_is (const void *x, const sim_class *c);	/* x is c */
sim_object *sim_qua (void *x, const sim_class *c);	/* error if not in c */
/* The procedure bound to a virtual slot of x's class; error if x is none or
   the virtual has no match.  */
void (*sim_virtual (void *x, uint32_t slot)) (void);

/* ---- Arrays ---------------------------------------------------------- */

enum sim_elem_kind
{
  SIM_ELEM_PLAIN,
  SIM_ELEM_REF,			/* object references, for the collector */
  SIM_ELEM_TEXT
};

typedef struct sim_array
{
  uint32_t dims;
  uint32_t elem_size;
  uint32_t kind;		/* enum sim_elem_kind */
  sim_int count;		/* number of elements */
  char *data;
  sim_int bounds[];		/* lower and upper bound of each dimension */
} sim_array;

/* bounds holds 2 * dims integers.  The elements start zeroed, texts as
   notext.  */
sim_array *sim_array_new (uint32_t elem_size, uint32_t kind, uint32_t dims,
			  const sim_int *bounds);
sim_array *sim_array_copy (const sim_array *a);	/* for value parameters */
void *sim_elem1 (sim_array *a, sim_int i);	/* checked */
void *sim_elem2 (sim_array *a, sim_int i, sim_int j);
void *sim_elemn (sim_array *a, uint32_t n, const sim_int *index);
sim_int sim_lowerbound (const sim_array *a, sim_int k);
sim_int sim_upperbound (const sim_array *a, sim_int k);

/* ---- Text: a reference to part of a text object -------------------- */

typedef struct sim_textobj
{
  uint32_t size;
  bool konst;			/* text constants may not be changed */
  sim_char *chars;
} sim_textobj;

typedef struct
{
  sim_textobj *obj;		/* NULL for notext */
  uint32_t start;		/* offset of the first character in obj */
  uint32_t length;
  uint32_t off;			/* pos - 1, so that zeroed memory is notext */
} sim_text;

#define SIM_TEXTOBJ(s, n) { (n), true, (sim_char *) (s) }
#define SIM_TEXT(o) ((sim_text) { &(o), 0, (o).size, 0 })
#define SIM_NOTEXT ((sim_text) { NULL, 0, 0, 0 })

sim_text sim_blanks (sim_int n);
sim_text sim_copy (sim_text t);
sim_text sim_concat (sim_text a, sim_text b);
void sim_textassign (sim_text to, sim_text from);	/* value assignment */
int sim_textcmp (sim_text a, sim_text b);
bool sim_textsame (sim_text a, sim_text b);	/* a == b */
sim_text sim_upcase (sim_text t);
sim_text sim_lowcase (sim_text t);

sim_int sim_t_length (sim_text t);
sim_int sim_t_pos (sim_text t);
sim_int sim_t_start (sim_text t);
bool sim_t_more (sim_text t);
bool sim_t_constant (sim_text t);
sim_text sim_t_main (sim_text t);
sim_text sim_t_sub (sim_text t, sim_int i, sim_int n);
sim_text sim_t_strip (sim_text t);
void sim_t_setpos (sim_text *t, sim_int i);
sim_char sim_t_getchar (sim_text *t);
void sim_t_putchar (sim_text *t, sim_char c);
void sim_t_putint (sim_text *t, sim_int i);
void sim_t_putfrac (sim_text *t, sim_int i, sim_int n);
void sim_t_putfix (sim_text *t, sim_real r, sim_int n);
void sim_t_putreal (sim_text *t, sim_real r, sim_int n);
sim_int sim_t_getint (sim_text *t);
sim_int sim_t_getfrac (sim_text *t);
sim_real sim_t_getreal (sim_text *t);

/* The characters editing and de-editing use for the power of ten and the
   decimal mark; each sets its character and gives the one before.  */
sim_char sim_lowten (sim_char c);
sim_char sim_decimalmark (sim_char c);

/* ---- Files ------------------------------------------------------------- */

/* What the file classes of the environment (environment.sim) call.  A file
   has an image, a text whose pos is the file's position, a handle, 0 while
   closed, and the access modes setaccess has set, given to open and close.  */
enum sim_file_kind
{
  SIM_FILE,			/* file or imagefile, never opened */
  SIM_INFILE,
  SIM_OUTFILE,
  SIM_PRINTFILE,
  SIM_DIRECTFILE,
  SIM_INBYTEFILE,
  SIM_OUTBYTEFILE,
  SIM_DIRECTBYTEFILE
};

sim_int sim_file_std (sim_int kind);	/* stdin or stdout */
/* 0 if it cannot; the length of the image is a directfile's for good.  */
sim_int sim_file_open (sim_text name, sim_int kind, sim_int modes, sim_int length);
bool sim_file_close (sim_int h, sim_int modes);
/* The modes with mode set, or -1 if mode is not one for the kind.  */
sim_int sim_file_setaccess (sim_int modes, sim_int kind, sim_text mode);
bool sim_file_checkpoint (sim_int h);

/* A directfile's locations and locks.  */
void sim_file_locate (sim_int h, sim_int i);
sim_int sim_file_location (sim_int h);
sim_int sim_file_lastloc (sim_int h);
sim_int sim_file_maxloc (sim_int h);
bool sim_file_deleteimage (sim_int h);
sim_int sim_file_lock (sim_int h, sim_real t, sim_int i, sim_int j);
bool sim_file_unlock (sim_int h);
bool sim_file_locked (sim_int h);

/* Bytes, and a directbytefile's texts of bytes.  */
sim_int sim_file_inbyte (sim_int h);
void sim_file_outbyte (sim_int h, sim_int x);
sim_text sim_file_inbytes (sim_int h, sim_text t);
void sim_file_outbytes (sim_int h, sim_text t);

/* A printfile's lines and pages.  */
void sim_file_paging (sim_int h, sim_int lines, sim_int spacing);
sim_int sim_file_line (sim_int h);
sim_int sim_file_page (sim_int h);
void sim_file_eject (sim_int h, sim_int n);

void sim_file_outimage (sim_text *img, sim_int h);
void sim_file_breakoutimage (sim_text *img, sim_int h);
void sim_file_outchar (sim_text *img, sim_int h, sim_char c);
void sim_file_outtext (sim_text *img, sim_int h, sim_text t);
void sim_file_outint (sim_text *img, sim_int h, sim_int i, sim_int w);
void sim_file_outfix (sim_text *img, sim_int h, sim_real r, sim_int n, sim_int w);
void sim_file_outreal (sim_text *img, sim_int h, sim_real r, sim_int n, sim_int w);
void sim_file_outfrac (sim_text *img, sim_int h, sim_int i, sim_int n, sim_int w);
void sim_file_outrecord (sim_text *img, sim_int h);

void sim_file_inimage (sim_text *img, sim_int h);
bool sim_file_endfile (sim_int h);
sim_char sim_file_inchar (sim_text *img, sim_int h);
bool sim_file_lastitem (sim_text *img, sim_int h);
sim_int sim_file_inint (sim_text *img, sim_int h);
sim_real sim_file_inreal (sim_text *img, sim_int h);
sim_int sim_file_infrac (sim_text *img, sim_int h);
bool sim_file_inrecord (sim_text *img, sim_int h);
sim_text sim_file_intext (sim_text *img, sim_int h, sim_int n);

/* The objects sysin and sysout, made by the environment at the start.  */
void sim_set_sysfiles (void *in, void *out);
void *sim_sysin (void);
void *sim_sysout (void);

/* ---- Arithmetic ------------------------------------------------------ */

sim_int sim_round (sim_real r);	/* real to integer conversion */
sim_int sim_entier (sim_real r);
sim_int sim_idiv (sim_int a, sim_int b);	/* a // b */
sim_int sim_mod (sim_int a, sim_int b);
sim_int sim_rem (sim_int a, sim_int b);
sim_int sim_powii (sim_int a, sim_int b);
sim_real sim_powri (sim_real a, sim_int b);
sim_real sim_powrr (sim_real a, sim_real b);
sim_int sim_absi (sim_int a);
sim_int sim_signi (sim_int a);
sim_int sim_signr (sim_real a);
sim_int sim_maxi (sim_int a, sim_int b);
sim_int sim_mini (sim_int a, sim_int b);
sim_real sim_sqrt (sim_real r);
sim_real sim_ln (sim_real r);
sim_real sim_log10 (sim_real r);
sim_real sim_addepsilon (sim_real r);
sim_real sim_subepsilon (sim_real r);
sim_real sim_cotan (sim_real r);
sim_real sim_arcsin (sim_real r);
sim_real sim_arccos (sim_real r);
sim_real sim_arctan2 (sim_real y, sim_real x);
sim_char sim_tochar (sim_int i);
sim_int sim_rank (sim_char c);
bool sim_letter (sim_char c);
bool sim_digit (sim_char c);

/* The test of a step-until element: (v - until) * sign (step) <= 0.  */
bool sim_fortest_i (sim_int v, sim_int until, sim_int step);
bool sim_fortest_r (sim_real v, sim_real until, sim_real step);

/* ---- Random drawing ---------------------------------------------------- */

/* Each advances the stream *u by a basic drawing for each number it
   draws (9.9); the arrays are one-dimensional and of reals.  */
bool sim_draw (sim_real a, sim_int *u);
sim_int sim_randint (sim_int a, sim_int b, sim_int *u);
sim_real sim_uniform (sim_real a, sim_real b, sim_int *u);
sim_real sim_normal (sim_real a, sim_real b, sim_int *u);
sim_real sim_negexp (sim_real a, sim_int *u);
sim_int sim_poisson (sim_real a, sim_int *u);
sim_real sim_erlang (sim_real a, sim_real b, sim_int *u);
sim_int sim_discrete (const sim_array *a, sim_int *u);
sim_real sim_linear (const sim_array *a, const sim_array *b, sim_int *u);
sim_int sim_histd (const sim_array *a, sim_int *u);
void sim_histo (sim_array *a, const sim_array *b, sim_real c, sim_real d);	/* 9.11 */

/* ---- Coroutines -------------------------------------------------------- */

/* Simula's sequencing of objects: x is the object detaching, resumed or
   called.  */
void sim_detach (void *x);
void sim_resume (void *x);
void sim_call (void *x);

/* The quasi-parallel system kept in *slot, a system head's frame field,
   made on first use; the program's for a null slot.  */
void *sim_system (void **slot);
/* x's system if x is a prefixed block, else NULL.  */
void *sim_block_system (void *x);

/* ---- Labels and non-local jumps ------------------------------------- */

/* A label value: the frame (or object) of the activation of the label's
   block, and the label's code.  The low 16 bits of the code are the label's
   index among those reached by unwinding, from 1: index 0 is the point at
   which a class body runs the body of the next prefix level.  The bits above
   are the prefix level of the class body whose label it is, 0 for a label
   of any other block.  */
typedef struct
{
  void *frame;
  int index;
} sim_label;

/* An unwind point: a block activation with labels that jumps from other
   functions can reach.  The records form a stack, innermost on top.  */
typedef struct sim_unwind
{
  struct sim_unwind *prev;
  void *frame;
  int level;			/* the prefix level of a class body, else 0 */
  jmp_buf jb;
} sim_unwind;

void sim_unwind_push (sim_unwind *u, void *frame, int level);
void sim_unwind_pop (sim_unwind *u);
/* Unwinds to the activation of the label and longjmps to its unwind
   point, which then reads the label with sim_label_index.  The bodies of
   the prefix levels of an object are one block: a label of a level not yet
   running is reached by unwinding to the innermost running level and
   running the bodies of the levels in between from their inner points.  */
_Noreturn void sim_goto (sim_label l);
int sim_label_index (void);
/* At the start of a class body of the given level: 0 to run it, else 1 plus
   the index of the label to continue at, 1 for the inner point.  */
int sim_enter (void *obj, int level);
/* The zero-based element of a switch of n elements, checked.  */
sim_int sim_switch_index (sim_int i, sim_int n);

/* ---- Name parameters ------------------------------------------------- */

/* A name parameter: a thunk `T fn (void *env, sim_int op, T v, void *loc)`
   that gets the actual parameter's value (op 0) or assigns v to it (op 1,
   or 2 for a text value assignment), evaluated in env.  Op 3 locates the
   actual in the void * that loc points to, ahead of an assignment's right
   part; an assignment with the same loc stores there.  */
typedef struct
{
  void (*fn) (void);
  void *env;
} sim_name;

_Noreturn void sim_name_assign_error (void);

/* ---- External C procedures ------------------------------------------- */

/* Values passed to C as cim passes them.  A NUL-terminated copy of a
   text, never freed, and the address of its first character (NULL for
   notext); the address of an array's first element, and of a copy of the
   elements, never freed; and a C string's characters as a new text (notext
   for NULL).  */
char *sim_text_cstr (sim_text t);
char *sim_text_chars (sim_text t);
void *sim_array_elems (sim_array *a);
void *sim_array_elems_copy (sim_array *a);
sim_text sim_cstr_text (const char *s);

/* ---- C calling Simula --------------------------------------------------- */

/* What a module's generated header of exports also declares: runtimes,
   and handles, which keep objects alive for the collector until freed.  */
#ifndef SIMC_API
#define SIMC_API
typedef struct sim_handle_s *sim_handle;
typedef struct sim_runtime sim_runtime;
/* A runtime holds a Simula program's stacks, heap and handles; a process
   may have several, sharing nothing.  A thread works in one at a time,
   and calls into Simula only while it does.  sim_start makes a runtime
   with sysin and sysout, and enters it on this thread, in the C
   program's own main or in a thread of its own.  The runtime is used
   by one thread at a time: another thread may take it over after this
   one has left it, with sim_runtime_enter and sim_runtime_leave around
   its calls.  Exports, handles and callbacks work only in the runtime
   that made them.  C code called from a Simula program, and callbacks,
   need none of this.  */
sim_runtime *sim_start_at (int argc, char **argv, void *stack_top);
#define sim_start(argc, argv) \
  sim_start_at ((argc), (argv), __builtin_frame_address (0))
void sim_runtime_enter_at (sim_runtime *rt, void *stack_top);
#define sim_runtime_enter(rt) \
  sim_runtime_enter_at ((rt), __builtin_frame_address (0))
void sim_runtime_leave (void);

/* A runtime on a thread other than the process's main one that meets a
   run-time error ends its thread, not the process.  sim_runtime_error then
   gives the message with its position (NULL if the runtime has not failed),
   and sim_runtime_free frees a runtime that is not in use, failed or not,
   from any thread, also one that works in a runtime of its own.  */
const char *sim_runtime_error (sim_runtime *rt);
void sim_runtime_free_at (sim_runtime *rt, void *stack_top);
#define sim_runtime_free(rt) \
  sim_runtime_free_at ((rt), __builtin_frame_address (0))
/* Errors out unless this thread works in a runtime; every export begins
   with it.  */
void sim_check_entered (void);
/* The runtime this thread works in; NULL if none.  */
sim_runtime *sim_runtime_current (void);
/* At the end: writes what is left in sysout, frees the runtime and
   leaves it.  */
void sim_stop (void);
void sim_handle_free (sim_handle h);
#endif

sim_handle sim_handle_new (sim_object *x);	/* NULL for none */
sim_object *sim_handle_get (sim_handle h);	/* none for NULL */
/* A text as a new C string, owned by the caller; NULL for notext.  */
char *sim_text_cstr_or_null (sim_text t);

/* ---- Procedure parameters -------------------------------------------- */

/* A procedure as a value: fn takes env as its first parameter, then the
   parameters its specification gives.  */
typedef struct
{
  void (*fn) (void);
  void *env;
} sim_closure;

/* The arguments and result of a call from C through cim_call: what a
   callback adapter, f (env, args, result), reads and writes.  */
typedef union
{
  sim_int i;
  sim_real r;
  bool b;
  sim_char c;
  sim_text t;
  void *p;			/* an object, for a call through the lookup interface */
} sim_callarg;

sim_int sim_callarg_int (void *args, sim_int k);
sim_real sim_callarg_real (void *args, sim_int k);
bool sim_callarg_bool (void *args, sim_int k);
sim_char sim_callarg_char (void *args, sim_int k);
sim_text sim_callarg_text (void *args, sim_int k);
void sim_callresult_int (void *result, sim_int v);
void sim_callresult_real (void *result, sim_real v);
void sim_callresult_bool (void *result, bool v);
void sim_callresult_char (void *result, sim_char v);
void sim_callresult_text (void *result, sim_text v);

/* A closure kept on the heap, as the environment of an adapter.  */
void *sim_closure_box (sim_closure c);
sim_closure sim_closure_unbox (void *box);

/* ---- Procedures specified without parameters ------------------------- */

/* A formal procedure specified by its type alone has no parameters known
   where it is called.  Its closure's fn is R fn (void *env, void *args),
   R the type specified, and args describes the actual parameters; the
   procedure passed takes them apart with sim_args_get_*, which check each
   against its own formal parameter.  A type is one of enum sim_type and,
   for a reference, the qualification, NULL for none.  */
enum sim_type
{
  SIM_T_VOID,
  SIM_T_INT,
  SIM_T_REAL,
  SIM_T_BOOL,
  SIM_T_CHAR,
  SIM_T_TEXT,
  SIM_T_REF
};

void *sim_args_new (sim_int n);
/* An expression, as a name parameter of its own type; an array, of the
   element type given; a procedure, as a closure of the kind above; a
   value, from a procedure passing on the parameters it was called with.  */
void sim_args_name (void *args, sim_int k, sim_int type, const sim_class *q, sim_name n);
void sim_args_array (void *args, sim_int k, sim_int type, const sim_class *q, sim_array *a);
void sim_args_proc (void *args, sim_int k, sim_int type, const sim_class *q, sim_closure c);
void sim_args_put_int (void *args, sim_int k, sim_int v);
void sim_args_put_real (void *args, sim_int k, sim_real v);
void sim_args_put_bool (void *args, sim_int k, bool v);
void sim_args_put_char (void *args, sim_int k, sim_char v);
void sim_args_put_text (void *args, sim_int k, sim_text v);
void sim_args_put_ref (void *args, sim_int k, const sim_class *q, void *v);

void sim_args_count (void *args, sim_int n);	/* error unless n given */
sim_int sim_args_get_int (void *args, sim_int k);
sim_real sim_args_get_real (void *args, sim_int k);
bool sim_args_get_bool (void *args, sim_int k);
sim_char sim_args_get_char (void *args, sim_int k);
sim_text sim_args_get_text (void *args, sim_int k);
void *sim_args_get_ref (void *args, sim_int k, const sim_class *q);
sim_name sim_args_get_name (void *args, sim_int k, sim_int type, const sim_class *q);
sim_array *sim_args_get_array (void *args, sim_int k, sim_int type, const sim_class *q);
sim_name sim_args_get_array_name (void *args, sim_int k, sim_int type, const sim_class *q);
/* A procedure, as a closure of the kind above of the type given.  */
sim_closure sim_args_get_proc (void *args, sim_int k, sim_int type, const sim_class *q);
/* For a formal parameter of a kind no actual parameter can have here.  */
_Noreturn void sim_args_unsupported (void *args, sim_int k);

/* ---- Memory ---------------------------------------------------------- */

/* A zeroed block, freed by the collector once unreachable; ref_offsets says
   where its references are (SIM_REFS_END ends the list), NULL if none.  */
void *sim_alloc (size_t size, const uint32_t *ref_offsets);

/* ---- Errors ----------------------------------------------------------- */

/* The source file and the line being executed, for diagnostics.  Each
   statement sets the line and each procedure its file; procedures restore
   their caller's position on return.  */
struct sim_pos
{
  const char *source;
  uint32_t line;
};
extern __thread struct sim_pos sim_pos;

_Noreturn void sim_error (const char *fmt, ...);
void sim_warning (const char *fmt, ...);
_Noreturn void sim_user_error (sim_text t);

/* ---- Starting up ------------------------------------------------------- */

void sim_init (int argc, char **argv);

/* The command line, as cim gives it: the number of words, the program's
   name included, and the C argument vector as an integer.  */
sim_int sim_argc (void);
sim_int sim_argv (void);

/* For the sysenv module: command-line word i, counted from 0, and the
   environment's variables, counted from 1, each as a new text.  */
sim_text sim_sysenv_argument (sim_int i);
sim_int sim_sysenv_envcount (void);
sim_text sim_sysenv_envname (sim_int i);
sim_text sim_sysenv_envvalue (sim_int i);

/* Environmental enquiries and timing: simulaid with simid, the system's
   name and version, first; the date and time; the processor time used
   and the time since midnight, in seconds.  */
sim_text sim_simulaid (sim_text simid);
sim_text sim_datetime (void);
sim_real sim_cputime (void);
sim_real sim_clocktime (void);

int sim_main (void (*main_block) (void));	/* runs the program */

#endif
