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

extern sim_ctx sim_main_ctx;
extern sim_ctx *sim_cur;	/* the context running */
extern struct sim_system sim_program_system;
extern sim_label sim_goto_target;
/* The top of the program's own stack, above every Simula frame on it.  */
extern void *sim_main_stack_top;

/* The callbacks C holds, whose environments the collector keeps.  */
struct cim_callback_s
{
  sim_closure proc;
  struct cim_callback_s *prev, *next;
};
extern struct cim_callback_s *sim_callbacks;

/* The objects C holds handles to.  */
struct sim_handle_s
{
  sim_object *obj;
  struct sim_handle_s *prev, *next;
};
extern struct sim_handle_s *sim_handles;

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
