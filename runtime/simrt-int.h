/* simrt-int.h -- what the parts of the run-time system share among
   themselves: the coroutine contexts, which the collector scans.
   Copyright (C) 2026 Torstein Tauno Svendsen
   SPDX-License-Identifier: GPL-2.0-or-later WITH GCC-exception-2.0
   See EXCEPTION in this directory.  */

#ifndef SIMRT_INT_H
#define SIMRT_INT_H

#include "simrt.h"

/* A context is a stack with a suspended computation on it: the program's
   own stack, or the stack of an object whose class may detach.  Switching
   between them is done by sim_ctx_switch, written in assembly for each
   target (switch.S).  */
typedef struct sim_ctx
{
  void *sp;			/* while suspended */
  sim_unwind *unwind;		/* its unwind records, while suspended */
  struct sim_pos pos;		/* sim_pos, while suspended */
  sim_object *owner;		/* the object it belongs to; NULL for the
				   program's stack */
  void *stack;			/* the mapping, guard page first */
  size_t size;
  struct sim_ctx *next_free;	/* in the list of stacks to release */
} sim_ctx;

/* The sequencing state of an object that may detach.  The context comes
   first, so a pointer to it points to the component.  */
struct sim_component
{
  sim_ctx ctx;			/* its own stack */
  sim_ctx *rp;			/* while detached: the context its operating
				   chain continues in when reactivated */
  sim_ctx *ret;			/* while attached: the context to return to
				   when it detaches or ends */
  struct sim_system *sys;	/* the system it belongs to; NULL for an
				   independent component */
};

/* A quasi-parallel system: the objects local to a system head -- the
   program, a block declaring classes or a prefixed block -- and its main
   component, which runs while none of them is resumed.  */
struct sim_system
{
  sim_object *operating;	/* the resumed object now running, or NULL
				   while the main component runs */
  sim_ctx *main_rp;		/* where the main component continues when
				   reactivated */
};

/* The callbacks C holds, whose environments the collector keeps.  */
struct cim_callback_s
{
  sim_closure proc;
  struct sim_runtime *rt;	/* the runtime that made it */
  struct cim_callback_s *prev, *next;
};

/* The objects C holds handles to.  */
struct sim_handle_s
{
  sim_object *obj;
  struct sim_runtime *rt;	/* the runtime that made it */
  struct sim_handle_s *prev, *next;
};

/* Released stacks kept for reuse.  */
#define STACK_CACHE 256

struct gc_state;
struct sim_module_s;

/* Everything one Simula runtime keeps: its stacks, heap and handles.  A
   process may have several, sharing nothing; a thread works in the one it
   has entered, sim_rt.  */
struct sim_runtime
{
  sim_ctx main_ctx;		/* the stack of the thread that entered it */
  sim_ctx *cur;			/* the context running */
  /* The top of that stack, above every Simula frame on it.  */
  void *main_stack_top;
  bool failed;			/* ended in an error, text in error */
  char error[256];
  struct sim_system program_system;
  sim_label goto_target;	/* a jump to a label in another context,
				   made once that context runs */
  bool goto_pending;
  /* The label a jump into the body of a prefix level not yet running is
     heading for, until that level starts.  */
  sim_label entry;
  sim_unwind *unwind_top;
  int goto_index;
  sim_ctx *to_free;		/* stacks of terminated objects, released
				   once no longer in use */
  void *stack_cache[STACK_CACHE];
  int stack_cache_n;
  void *sysin_obj, *sysout_obj;
  struct cim_callback_s *callbacks;
  struct sim_handle_s *handles;
  const struct sim_module_s **modules;	/* the modules the host added */
  size_t nmodules;
  /* Where the names are found after those: NULL for the registry.  */
  const struct sim_module_s *(*provider_nth) (void *ctx, unsigned i);
  void *provider_ctx;
  bool entered;			/* a thread is working in it */
  struct gc_state *gc;
};

/* Errors out unless this thread works in rt: what is `what` belongs to
   another.  */
void sim_check_owner (const struct sim_runtime *rt, const char *what);

/* The runtime this thread works in; NULL outside any.  */
extern __thread struct sim_runtime *sim_rt;

#define sim_main_ctx (sim_rt->main_ctx)
#define sim_cur (sim_rt->cur)
#define sim_program_system (sim_rt->program_system)
#define sim_goto_target (sim_rt->goto_target)
#define sim_main_stack_top (sim_rt->main_stack_top)
#define sim_callbacks (sim_rt->callbacks)
#define sim_handles (sim_rt->handles)

/* A runtime's collector state: made and freed with it.  */
struct gc_state *sim_gc_new (void);
void sim_gc_free (struct gc_state *g);
/* Writes the collector's statistics, if SIMULA_GC_STATS asks.  */
void sim_gc_report (void);

/* Releases the stack of a component that will never run again.  */
void sim_release_stack (sim_ctx *c);

/* Allocation kinds, telling the collector where a block's references
   are.  */
enum sim_gc_kind
{
  SIM_GC_PLAIN,			/* none */
  SIM_GC_REFS,			/* at the offsets given */
  SIM_GC_OBJECT,		/* the header's, and at the offsets given */
  SIM_GC_ARRAY,			/* the elements, by the array's kind */
  SIM_GC_COMPONENT,		/* a struct sim_component, and its stack */
  SIM_GC_WORDS			/* every word, as a possible pointer */
};

/* A zeroed block of `size` bytes.  */
void *sim_gc_alloc (size_t size, enum sim_gc_kind kind, const uint32_t *refs);

#endif
