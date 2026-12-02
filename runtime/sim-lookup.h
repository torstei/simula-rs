/* sim-lookup.h -- finding, making and calling Simula's classes and
   procedures by name from C, in a runtime the thread has entered.
   Copyright (C) 2026 Torstein Tauno Svendsen
   SPDX-License-Identifier: GPL-2.0-or-later WITH GCC-exception-2.0
   See EXCEPTION in this directory.

   Every module describes its top-level classes and procedures in a
   constant MODULE__module, which the header simc writes for the module
   declares.  A host adds the modules it wants to a runtime, then finds
   classes, makes instances and calls methods through that runtime:

     sim_runtime_add_module (rt, &bank__module);
     const sim_xclass *c = sim_find_class (rt, "account");
     sim_handle a = sim_create_instance (rt, c, (sim_value[]) {
         sim_text_value ("Ada"), sim_real_value (100.0) }, 2);
     sim_call_method (rt, a, sim_find_method (rt, c, "deposit", 0),
                      (sim_value[]) { sim_real_value (25.5) }, 1);

   Names are found without regard to case, as in Simula.  An argument is
   checked against the description: its number and kind, and a handle
   must hold an object of the parameter's class.  Integers, reals,
   booleans, characters, texts and objects can be passed; the other types
   are described but cannot be passed yet, and calling such a procedure is
   an error saying so.  Handles are the runtime's, freed with
   sim_handle_free.  */

#ifndef SIM_LOOKUP_H
#define SIM_LOOKUP_H

#include "simrt.h"

/* The Simula type of a value, whether or not the calls below can pass it.  */
enum
{
  SIM_X_VOID, SIM_X_INT, SIM_X_REAL, SIM_X_BOOL, SIM_X_CHAR, SIM_X_TEXT,
  SIM_X_REF,			/* cls: the class; NULL for none's type */
  SIM_X_ARRAY,			/* elem: the element type; dims, 0 if unknown */
  SIM_X_LABEL,
  SIM_X_PROCEDURE		/* sig: its parameters and result */
};

typedef struct sim_xtype
{
  uint8_t kind;
  uint8_t dims;
  const sim_class *cls;
  const struct sim_xtype *elem;
  const struct sim_xproc *sig;
} sim_xtype;

/* How a parameter is passed, apart from its type.  */
enum { SIM_X_VALUE, SIM_X_REFERENCE, SIM_X_NAME };

typedef struct
{
  const char *name;
  sim_xtype type;
  uint8_t mode;
} sim_xparam;

/* Attributes and methods a class's heading protects.  */
enum { SIM_X_HIDDEN = 1, SIM_X_PROTECTED = 2 };

/* A procedure, constructor or method.  */
typedef struct sim_xproc
{
  const char *name;		/* "new" for a constructor */
  uint32_t flags;
  uint32_t nparams;		/* a method's object is not among them */
  const sim_xparam *params;
  sim_xtype result;
  const sim_class *cls;		/* of a method: where it is declared */
  void (*fn) (void);		/* the compiled procedure; NULL for a virtual */
  int32_t slot;			/* of a virtual procedure; -1 otherwise */
  /* Calls fn with self and the arguments, storing the result; NULL if a
     parameter or the result is of a type the thunks do not pass yet.  */
  void (*thunk) (void (*fn) (void), void *self, sim_callarg *args,
		 sim_callarg *result);
} sim_xproc;

typedef struct
{
  const char *name;
  uint32_t flags;
  sim_xtype type;
  uint32_t offset;		/* in the object's struct */
} sim_xattr;

typedef struct sim_xclass
{
  const sim_class *cls;		/* its name and prefix are there */
  const sim_xproc *ctor;
  uint32_t nmethods;
  const sim_xproc *methods;	/* declared here, and virtuals */
  uint32_t nattrs;
  const sim_xattr *attrs;	/* declared here */
} sim_xclass;

typedef struct sim_module_s
{
  uint32_t version;
  const char *name;
  uint32_t nprocs;
  const sim_xproc *procs;
  uint32_t nclasses;
  const sim_xclass *classes;
} sim_module;

#define SIM_X_VERSION 1

typedef struct
{
  uint8_t kind;			/* SIM_X_INT, ... as in sim_xtype */
  union
  {
    sim_int i;
    sim_real r;
    bool b;
    sim_char c;
    const char *t;		/* in: copied into a new text; out: a new C
				   string, to free; NULL for notext */
    sim_handle h;		/* in: none if NULL; out: a new handle, to free */
  };
} sim_value;

sim_value sim_int_value (sim_int i);
sim_value sim_real_value (sim_real r);
sim_value sim_bool_value (bool b);
sim_value sim_char_value (sim_char c);
sim_value sim_text_value (const char *t);
sim_value sim_ref_value (sim_handle h);

/* Makes the runtime know a module; it starts with none.  */
void sim_runtime_add_module (sim_runtime *rt, const sim_module *m);

/* Found among the runtime's modules; NULL if there is none.  A name may be
   qualified, "module.name".  */
const sim_xclass *sim_find_class (sim_runtime *rt, const char *name);
const sim_xproc *sim_find_proc (sim_runtime *rt, const char *name);
/* In the class and then its prefixes; `allow` is SIM_X_HIDDEN and
   SIM_X_PROTECTED, or both, to find those too, and 0 to find only what a
   program outside the class may use.  */
const sim_xproc *sim_find_method (sim_runtime *rt, const sim_xclass *c,
				  const char *name, unsigned allow);
const sim_xattr *sim_find_attr (sim_runtime *rt, const sim_xclass *c,
				const char *name, unsigned allow);
/* The description of an object's class, among the runtime's modules.  */
const sim_xclass *sim_class_of (sim_runtime *rt, sim_handle obj);

sim_handle sim_create_instance (sim_runtime *rt, const sim_xclass *c,
				const sim_value *args, unsigned n);
sim_value sim_call_method (sim_runtime *rt, sim_handle obj,
			   const sim_xproc *m, const sim_value *args,
			   unsigned n);
sim_value sim_call_proc (sim_runtime *rt, const sim_xproc *p,
			 const sim_value *args, unsigned n);
sim_value sim_get_attr (sim_runtime *rt, sim_handle obj, const sim_xattr *a);
void sim_set_attr (sim_runtime *rt, sim_handle obj, const sim_xattr *a,
		   sim_value v);

#endif
