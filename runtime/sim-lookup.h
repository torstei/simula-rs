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

   Modules can also be registered in a process-wide registry, which a
   runtime reads unless it was started with a provider of its own
   (sim_start_with): a module compiled with simc --register registers
   itself when its object is loaded, so that every runtime finds it.

   Names are found without regard to case, as in Simula.  An argument is
   checked against the description: its number and kind, and a handle
   must hold an object of the parameter's class.  Integers, reals,
   booleans, characters, texts, objects and arrays of integers, reals,
   booleans or characters can be passed; the other types are described but
   cannot be passed yet, and calling such a procedure is an error saying so.  Handles are the runtime's, freed with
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
    struct
    {
      uint8_t elem;		/* SIM_X_INT, SIM_X_REAL, SIM_X_BOOL or SIM_X_CHAR */
      uint8_t dims;		/* 0 for none */
      const sim_int *bounds;	/* lower and upper bound of each dimension */
      void *data;		/* the caller's elements, row by row */
    } a;			/* in only: see sim_array_value */
  };
} sim_value;

sim_value sim_int_value (sim_int i);
sim_value sim_real_value (sim_real r);
sim_value sim_bool_value (bool b);
sim_value sim_char_value (sim_char c);
sim_value sim_text_value (const char *t);
sim_value sim_ref_value (sim_handle h);
/* An array of integers (sim_int), reals (sim_real), booleans (bool) or
   characters (sim_char) laid out row by row, indexed from the bounds given
   for each dimension.  The call copies the elements into a Simula array and,
   for a parameter passed by reference, copies them back, so the data and
   bounds must stay valid until it returns.  dims 0 is an array that is
   none.  */
sim_value sim_array_value (unsigned elem, unsigned dims, const sim_int *bounds, void *data);

/* An argument list and a result owned by the caller, independent of any
   runtime: they can be built, read and freed on any thread, and by code
   that cannot build a sim_value, such as Simula through an external C
   procedure.  A text put in a list is copied; a handle is only held.  */
typedef struct sim_arglist sim_arglist;
typedef struct sim_result sim_result;

sim_arglist *sim_arglist_new (void);
void sim_arglist_clear (sim_arglist *a);
void sim_arglist_free (sim_arglist *a);
unsigned sim_arglist_count (const sim_arglist *a);
void sim_arglist_int (sim_arglist *a, sim_int i);
void sim_arglist_real (sim_arglist *a, sim_real r);
void sim_arglist_bool (sim_arglist *a, bool b);
void sim_arglist_char (sim_arglist *a, sim_char c);
void sim_arglist_text (sim_arglist *a, const char *t);
void sim_arglist_ref (sim_arglist *a, sim_handle h);
/* As sim_array_value: the list copies the bounds, not the elements.  */
void sim_arglist_array (sim_arglist *a, unsigned elem, unsigned dims, const sim_int *bounds, void *data);
void sim_arglist_array1 (sim_arglist *a, unsigned elem, sim_int lo, sim_int hi, void *data);
void sim_arglist_array2 (sim_arglist *a, unsigned elem, sim_int lo1, sim_int hi1, sim_int lo2, sim_int hi2, void *data);

sim_result *sim_result_new (void);
void sim_result_free (sim_result *r);
/* SIM_X_VOID until a call has filled it in.  The accessors below are for
   the kind it has: reading another is an error.  */
unsigned sim_result_kind (const sim_result *r);
sim_int sim_result_int (const sim_result *r);
sim_real sim_result_real (const sim_result *r);
bool sim_result_bool (const sim_result *r);
sim_char sim_result_char (const sim_result *r);
/* Owned by the result, until the next call that fills it in or its free;
   NULL for notext.  */
const char *sim_result_text (const sim_result *r);
/* An array has its own copy of the elements, row by row, until the result
   is filled in again or freed.  The bounds count dimensions from 1.  An array
   that is none has no dimensions, count 0 and no data.  */
unsigned sim_result_array_elem (const sim_result *r);
unsigned sim_result_array_dims (const sim_result *r);
sim_int sim_result_array_lower (const sim_result *r, unsigned dim);
sim_int sim_result_array_upper (const sim_result *r, unsigned dim);
sim_int sim_result_array_count (const sim_result *r);
void *sim_result_array_data (const sim_result *r);
/* The element at a position counted from 0, row by row.  */
sim_int sim_result_array_int (const sim_result *r, sim_int pos);
sim_real sim_result_array_real (const sim_result *r, sim_int pos);
bool sim_result_array_bool (const sim_result *r, sim_int pos);
sim_char sim_result_array_char (const sim_result *r, sim_int pos);
/* The handle the call made, which is the caller's to free with
   sim_handle_free in the runtime, once; the result does not free it.  None
   is NULL.  */
sim_handle sim_result_ref (const sim_result *r);

/* Makes the runtime know a module, in addition to those its provider
   offers; a module added is found before the provider's.  */
void sim_runtime_add_module (sim_runtime *rt, const sim_module *m);

/* Where a runtime finds modules besides those added to it: the i-th, or
   NULL past the last.  It is called from the threads that use the
   runtime, and what it returns must stay valid as long as the runtime
   does.  The order is the order names are found in, and a name that is in
   more than one module is an error unless it is qualified.  */
typedef struct sim_module_provider
{
  const sim_module *(*nth) (void *ctx, unsigned i);
  void *ctx;
} sim_module_provider;

/* A process-wide list of modules, to which a module registers itself when
   its object is loaded (simc -c --register) or its host calls
   sim_register_module.  A registered module is never removed, so a shared
   object that registered must stay loaded.  Registering a description
   twice is the same as once; false if its format is not this runtime's.  */
bool sim_register_module (const sim_module *m);

/* The registry as a provider: what sim_start uses, and what a provider of
   one's own can take its modules from.  */
sim_module_provider sim_default_modules (void);

/* A provider of the modules in a NULL-terminated array, which must stay
   as long as the runtime does.  */
sim_module_provider sim_modules_array (const sim_module *const *modules);

/* sim_start with a provider in place of the registry; the same entry
   rules as sim_start apply.  */
sim_runtime *sim_start_with_at (int argc, char **argv, sim_module_provider provider, void *stack_top);
#define sim_start_with(argc, argv, provider) \
  sim_start_with_at ((argc), (argv), (provider), __builtin_frame_address (0))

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

/* The calls above, with an argument list and a result.  The result takes
   what the call returns, replacing what it held.  */
sim_handle sim_create_instance_with (sim_runtime *rt, const sim_xclass *c,
				     const sim_arglist *args);
void sim_call_method_with (sim_runtime *rt, sim_handle obj,
			   const sim_xproc *m, const sim_arglist *args,
			   sim_result *result);
void sim_call_proc_with (sim_runtime *rt, const sim_xproc *p,
			 const sim_arglist *args, sim_result *result);
void sim_get_attr_with (sim_runtime *rt, sim_handle obj, const sim_xattr *a,
			sim_result *result);
/* Assigns the list's one value.  */
void sim_set_attr_with (sim_runtime *rt, sim_handle obj, const sim_xattr *a,
			const sim_arglist *value);

#endif
