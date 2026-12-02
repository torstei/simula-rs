/* lookup.c -- finding, making and calling Simula's classes and procedures
   by name from C.
   Copyright (C) 2026 Torstein Tauno Svendsen
   SPDX-License-Identifier: GPL-2.0-or-later WITH GCC-exception-2.0
   See EXCEPTION in this directory.  */

#include "simrt-int.h"
#include "sim-lookup.h"

#include <inttypes.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>

sim_value sim_int_value (sim_int i) { return (sim_value) { .kind = SIM_X_INT, .i = i }; }
sim_value sim_real_value (sim_real r) { return (sim_value) { .kind = SIM_X_REAL, .r = r }; }
sim_value sim_bool_value (bool b) { return (sim_value) { .kind = SIM_X_BOOL, .b = b }; }
sim_value sim_char_value (sim_char c) { return (sim_value) { .kind = SIM_X_CHAR, .c = c }; }
sim_value sim_text_value (const char *t) { return (sim_value) { .kind = SIM_X_TEXT, .t = t }; }
sim_value sim_ref_value (sim_handle h) { return (sim_value) { .kind = SIM_X_REF, .h = h }; }

sim_value
sim_array_value (unsigned elem, unsigned dims, const sim_int *bounds, void *data)
{
  return (sim_value) { .kind = SIM_X_ARRAY, .a = { (uint8_t) elem, (uint8_t) dims, bounds, data } };
}

/* The size of an element of an array C can pass; 0 for the others.  */
static size_t
elem_size (unsigned kind)
{
  switch (kind)
    {
    case SIM_X_INT: return sizeof (sim_int);
    case SIM_X_REAL: return sizeof (sim_real);
    case SIM_X_BOOL: return sizeof (bool);
    case SIM_X_CHAR: return sizeof (sim_char);
    default: return 0;
    }
}

/* ---- Argument lists and results ----------------------------------------- */

struct sim_arglist
{
  sim_value *v;
  unsigned n, cap;
};

struct sim_result
{
  sim_value v;
  char *text;			/* v.t, when a text, which the result owns */
  sim_int *bounds;		/* of an array, which the result owns with its data */
  void *data;
  sim_int count;
};

static void *
xalloc (void *p, size_t n)
{
  p = realloc (p, n);
  if (!p)
    sim_error ("out of memory");
  return p;
}

sim_arglist *
sim_arglist_new (void)
{
  sim_arglist *a = calloc (1, sizeof *a);
  if (!a)
    sim_error ("out of memory");
  return a;
}

void
sim_arglist_clear (sim_arglist *a)
{
  for (unsigned i = 0; i < a->n; i++)
    {
      if (a->v[i].kind == SIM_X_TEXT)
	free ((char *) a->v[i].t);
      else if (a->v[i].kind == SIM_X_ARRAY)
	free ((sim_int *) a->v[i].a.bounds);
    }
  a->n = 0;
}

void
sim_arglist_free (sim_arglist *a)
{
  if (!a)
    return;
  sim_arglist_clear (a);
  free (a->v);
  free (a);
}

unsigned
sim_arglist_count (const sim_arglist *a)
{
  return a->n;
}

static void
arglist_add (sim_arglist *a, sim_value v)
{
  if (a->n == a->cap)
    {
      a->cap = a->cap ? 2 * a->cap : 4;
      a->v = xalloc (a->v, a->cap * sizeof *a->v);
    }
  a->v[a->n++] = v;
}

void sim_arglist_int (sim_arglist *a, sim_int i) { arglist_add (a, sim_int_value (i)); }
void sim_arglist_real (sim_arglist *a, sim_real r) { arglist_add (a, sim_real_value (r)); }
void sim_arglist_bool (sim_arglist *a, bool b) { arglist_add (a, sim_bool_value (b)); }
void sim_arglist_char (sim_arglist *a, sim_char c) { arglist_add (a, sim_char_value (c)); }
void sim_arglist_ref (sim_arglist *a, sim_handle h) { arglist_add (a, sim_ref_value (h)); }

void
sim_arglist_text (sim_arglist *a, const char *t)
{
  char *copy = NULL;
  if (t)
    {
      copy = xalloc (NULL, strlen (t) + 1);
      strcpy (copy, t);
    }
  arglist_add (a, sim_text_value (copy));
}

void
sim_arglist_array (sim_arglist *l, unsigned elem, unsigned dims, const sim_int *bounds, void *data)
{
  sim_int *copy = NULL;
  if (elem > SIM_X_CHAR || !elem_size (elem))
    sim_error ("an array of this type cannot be passed from C yet");
  if (dims > 255)
    sim_error ("an array of %u dimensions", dims);
  if (dims)
    {
      copy = xalloc (NULL, 2 * dims * sizeof *copy);
      memcpy (copy, bounds, 2 * dims * sizeof *copy);
    }
  arglist_add (l, sim_array_value (elem, dims, copy, data));
}

void
sim_arglist_array1 (sim_arglist *l, unsigned elem, sim_int lo, sim_int hi, void *data)
{
  sim_arglist_array (l, elem, 1, (sim_int[]) { lo, hi }, data);
}

void
sim_arglist_array2 (sim_arglist *l, unsigned elem, sim_int lo1, sim_int hi1, sim_int lo2, sim_int hi2, void *data)
{
  sim_arglist_array (l, elem, 2, (sim_int[]) { lo1, hi1, lo2, hi2 }, data);
}

sim_result *
sim_result_new (void)
{
  sim_result *r = calloc (1, sizeof *r);
  if (!r)
    sim_error ("out of memory");
  return r;
}

static void
result_clear (sim_result *r)
{
  free (r->text);
  free (r->bounds);
  free (r->data);
  r->text = NULL;
  r->bounds = NULL;
  r->data = NULL;
  r->count = 0;
  r->v = (sim_value) { .kind = SIM_X_VOID };
}

void
sim_result_free (sim_result *r)
{
  if (r)
    {
      result_clear (r);
      free (r);
    }
}

/* The result takes v, whose text, if any, it now owns.  */
static void
result_set (sim_result *r, sim_value v)
{
  result_clear (r);
  r->text = v.kind == SIM_X_TEXT ? (char *) v.t : NULL;
  r->v = v;
}

/* The result takes a copy of the elements of an array, which may be none.  */
static void
result_set_array (sim_result *r, unsigned elem, const sim_array *arr)
{
  result_clear (r);
  r->v = sim_array_value (elem, arr ? arr->dims : 0, NULL, NULL);
  if (!arr)
    return;
  r->count = arr->count;
  r->bounds = xalloc (NULL, 2 * arr->dims * sizeof *r->bounds);
  memcpy (r->bounds, arr->bounds, 2 * arr->dims * sizeof *r->bounds);
  r->data = xalloc (NULL, arr->count ? (size_t) arr->count * arr->elem_size : 1);
  memcpy (r->data, arr->data, (size_t) arr->count * arr->elem_size);
  r->v.a.bounds = r->bounds;
  r->v.a.data = r->data;
}

static const sim_result *
result_is (const sim_result *r, unsigned kind, const char *what)
{
  if (r->v.kind != kind)
    sim_error ("the result is not %s", what);
  return r;
}

unsigned sim_result_kind (const sim_result *r) { return r->v.kind; }
sim_int sim_result_int (const sim_result *r) { return result_is (r, SIM_X_INT, "an integer")->v.i; }
sim_real sim_result_real (const sim_result *r) { return result_is (r, SIM_X_REAL, "a real")->v.r; }
bool sim_result_bool (const sim_result *r) { return result_is (r, SIM_X_BOOL, "a boolean")->v.b; }
sim_char sim_result_char (const sim_result *r) { return result_is (r, SIM_X_CHAR, "a character")->v.c; }
const char *sim_result_text (const sim_result *r) { return result_is (r, SIM_X_TEXT, "a text")->v.t; }
unsigned sim_result_array_elem (const sim_result *r) { return result_is (r, SIM_X_ARRAY, "an array")->v.a.elem; }
unsigned sim_result_array_dims (const sim_result *r) { return result_is (r, SIM_X_ARRAY, "an array")->v.a.dims; }
sim_int sim_result_array_count (const sim_result *r) { return result_is (r, SIM_X_ARRAY, "an array")->count; }
void *sim_result_array_data (const sim_result *r) { return result_is (r, SIM_X_ARRAY, "an array")->data; }

static sim_int
array_bound (const sim_result *r, unsigned dim, unsigned which)
{
  if (dim < 1 || dim > sim_result_array_dims (r))
    sim_error ("the array has no dimension %u", dim);
  return r->bounds[2 * (dim - 1) + which];
}

sim_int sim_result_array_lower (const sim_result *r, unsigned dim) { return array_bound (r, dim, 0); }
sim_int sim_result_array_upper (const sim_result *r, unsigned dim) { return array_bound (r, dim, 1); }

/* The address of an element, of the size and kind given.  */
static const void *
array_elem (const sim_result *r, unsigned kind, sim_int pos)
{
  if (sim_result_array_elem (r) != kind)
    sim_error ("the array does not hold these elements");
  if (pos < 0 || pos >= r->count)
    sim_error ("position %" PRId64 " is outside the array's %" PRId64 " elements", (int64_t) pos, (int64_t) r->count);
  return (const char *) r->data + (size_t) pos * elem_size (kind);
}

sim_int sim_result_array_int (const sim_result *r, sim_int pos) { return *(const sim_int *) array_elem (r, SIM_X_INT, pos); }
sim_real sim_result_array_real (const sim_result *r, sim_int pos) { return *(const sim_real *) array_elem (r, SIM_X_REAL, pos); }
bool sim_result_array_bool (const sim_result *r, sim_int pos) { return *(const bool *) array_elem (r, SIM_X_BOOL, pos); }
sim_char sim_result_array_char (const sim_result *r, sim_int pos) { return *(const sim_char *) array_elem (r, SIM_X_CHAR, pos); }

sim_handle sim_result_ref (const sim_result *r) { return result_is (r, SIM_X_REF, "an object")->v.h; }

void
sim_runtime_add_module (sim_runtime *rt, const sim_module *m)
{
  sim_check_owner (rt, "the runtime");
  if (m->version != SIM_X_VERSION)
    sim_error ("module %s is described in format %u, not the %u this runtime reads",
	       m->name, (unsigned) m->version, (unsigned) SIM_X_VERSION);
  for (size_t i = 0; i < rt->nmodules; i++)
    if (rt->modules[i] == m)
      return;
  const struct sim_module_s **a = realloc (rt->modules, (rt->nmodules + 1) * sizeof *a);
  if (!a)
    sim_error ("out of memory");
  rt->modules = a;
  rt->modules[rt->nmodules++] = m;
}

/* ---- Where a runtime's modules come from ------------------------------- */

/* The registry: every module registered in the process, in order, never
   removed.  */
static pthread_mutex_t registry_lock = PTHREAD_MUTEX_INITIALIZER;
static const sim_module **registry;
static unsigned registry_n, registry_cap;

bool
sim_register_module (const sim_module *m)
{
  bool ok = true;
  if (m->version != SIM_X_VERSION)
    {
      fprintf (stderr, "simrt: module %s is described in format %u, not the %u this runtime reads; not registered\n",
	       m->name, (unsigned) m->version, (unsigned) SIM_X_VERSION);
      return false;
    }
  pthread_mutex_lock (&registry_lock);
  for (unsigned i = 0; i < registry_n; i++)
    if (registry[i] == m)
      goto done;
  if (registry_n == registry_cap)
    {
      unsigned cap = registry_cap ? 2 * registry_cap : 16;
      const sim_module **a = realloc (registry, cap * sizeof *a);
      if (!a)
	{
	  fprintf (stderr, "simrt: out of memory registering module %s\n", m->name);
	  ok = false;
	  goto done;
	}
      registry = a;
      registry_cap = cap;
    }
  registry[registry_n++] = m;
done:
  pthread_mutex_unlock (&registry_lock);
  return ok;
}

static const sim_module *
registry_nth (void *ctx, unsigned i)
{
  const sim_module *m;
  (void) ctx;
  pthread_mutex_lock (&registry_lock);
  m = i < registry_n ? registry[i] : NULL;
  pthread_mutex_unlock (&registry_lock);
  return m;
}

sim_module_provider
sim_default_modules (void)
{
  return (sim_module_provider) { registry_nth, NULL };
}

static const sim_module *
array_nth (void *ctx, unsigned i)
{
  const sim_module *const *a = ctx;
  for (unsigned k = 0; k < i; k++)
    if (!a[k])
      return NULL;
  return a[i];
}

sim_module_provider
sim_modules_array (const sim_module *const *modules)
{
  return (sim_module_provider) { array_nth, (void *) modules };
}

sim_runtime *
sim_start_with_at (int argc, char **argv, sim_module_provider provider, void *stack_top)
{
  sim_runtime *rt = sim_start_at (argc, argv, stack_top);
  rt->provider_nth = provider.nth;
  rt->provider_ctx = provider.ctx;
  return rt;
}

/* The i-th module the runtime finds names in: those added to it, then the
   provider's.  One may be met twice; its descriptions are then the same.  */
static const sim_module *
module_at (const sim_runtime *rt, size_t i)
{
  if (i < rt->nmodules)
    return rt->modules[i];
  return (rt->provider_nth ? rt->provider_nth : registry_nth) (rt->provider_ctx, (unsigned) (i - rt->nmodules));
}

/* ---- Names ------------------------------------------------------------ */

static const char *
kind_name (const sim_xtype *t)
{
  switch (t->kind)
    {
    case SIM_X_VOID: return "no type";
    case SIM_X_INT: return "integer";
    case SIM_X_REAL: return "real";
    case SIM_X_BOOL: return "boolean";
    case SIM_X_CHAR: return "character";
    case SIM_X_TEXT: return "text";
    case SIM_X_REF: return t->cls ? t->cls->name : "ref";
    case SIM_X_ARRAY:
      switch (t->elem ? t->elem->kind : SIM_X_VOID)
	{
	case SIM_X_INT: return "integer array";
	case SIM_X_REAL: return "real array";
	case SIM_X_BOOL: return "boolean array";
	case SIM_X_CHAR: return "character array";
	case SIM_X_TEXT: return "text array";
	case SIM_X_REF: return "array of objects";
	default: return "array";
	}
    case SIM_X_LABEL: return "label";
    default: return "procedure";
    }
}

/* Splits "module.name" into the module's length and the name's start; a
   plain name has no module.  */
static const char *
split (const char *name, size_t *mlen)
{
  const char *dot = strchr (name, '.');
  *mlen = dot ? (size_t) (dot - name) : 0;
  return dot ? dot + 1 : name;
}

static bool
module_is (const sim_module *m, const char *name, size_t mlen)
{
  return !mlen || (strlen (m->name) == mlen && strncasecmp (m->name, name, mlen) == 0);
}

const sim_xclass *
sim_find_class (sim_runtime *rt, const char *name)
{
  const sim_xclass *found = NULL;
  size_t mlen;
  const char *n = split (name, &mlen);
  sim_check_owner (rt, "the runtime");
  const sim_module *m;
  for (size_t i = 0; (m = module_at (rt, i)); i++)
    {
      if (!module_is (m, name, mlen))
	continue;
      for (uint32_t k = 0; k < m->nclasses; k++)
	if (strcasecmp (m->classes[k].cls->name, n) == 0)
	  {
	    if (found && found != &m->classes[k])
	      sim_error ("class %s is in more than one module; qualify it as module.%s", n, n);
	    found = &m->classes[k];
	  }
    }
  return found;
}

const sim_xproc *
sim_find_proc (sim_runtime *rt, const char *name)
{
  const sim_xproc *found = NULL;
  size_t mlen;
  const char *n = split (name, &mlen);
  sim_check_owner (rt, "the runtime");
  const sim_module *m;
  for (size_t i = 0; (m = module_at (rt, i)); i++)
    {
      if (!module_is (m, name, mlen))
	continue;
      for (uint32_t k = 0; k < m->nprocs; k++)
	if (strcasecmp (m->procs[k].name, n) == 0)
	  {
	    if (found && found != &m->procs[k])
	      sim_error ("procedure %s is in more than one module; qualify it as module.%s", n, n);
	    found = &m->procs[k];
	  }
    }
  return found;
}

/* The description of a class among the runtime's modules.  */
static const sim_xclass *
xclass_of (const sim_runtime *rt, const sim_class *cls)
{
  const sim_module *m;
  for (size_t i = 0; (m = module_at (rt, i)); i++)
    for (uint32_t k = 0; k < m->nclasses; k++)
      if (m->classes[k].cls == cls)
	return &m->classes[k];
  return NULL;
}

const sim_xclass *
sim_class_of (sim_runtime *rt, sim_handle obj)
{
  sim_object *o = sim_handle_get (obj);
  sim_check_owner (rt, "the runtime");
  return o ? xclass_of (rt, o->cls) : NULL;
}

const sim_xproc *
sim_find_method (sim_runtime *rt, const sim_xclass *c, const char *name, unsigned allow)
{
  sim_check_owner (rt, "the runtime");
  for (; c; c = c->cls->prefix ? xclass_of (rt, c->cls->prefix) : NULL)
    for (uint32_t k = 0; k < c->nmethods; k++)
      if (strcasecmp (c->methods[k].name, name) == 0 && !(c->methods[k].flags & ~allow))
	return &c->methods[k];
  return NULL;
}

const sim_xattr *
sim_find_attr (sim_runtime *rt, const sim_xclass *c, const char *name, unsigned allow)
{
  sim_check_owner (rt, "the runtime");
  for (; c; c = c->cls->prefix ? xclass_of (rt, c->cls->prefix) : NULL)
    for (uint32_t k = 0; k < c->nattrs; k++)
      if (strcasecmp (c->attrs[k].name, name) == 0 && !(c->attrs[k].flags & ~allow))
	return &c->attrs[k];
  return NULL;
}

/* ---- Values ------------------------------------------------------------ */

static bool
passable (const sim_xtype *t)
{
  return t->kind <= SIM_X_REF;
}

/* As a parameter or attribute, which may also be an array of what C can pass.  */
static bool
passable_in (const sim_xtype *t)
{
  return passable (t) || (t->kind == SIM_X_ARRAY && t->elem && elem_size (t->elem->kind));
}

/* A Simula array holding a copy of the caller's elements; NULL if none.  */
static sim_array *
make_array (const char *what, const sim_xtype *t, sim_value v)
{
  sim_int bounds[2 * 255];
  sim_array *arr;
  if (v.a.elem != t->elem->kind)
    sim_error ("%s is %s, not an array of %s", what, kind_name (t),
	       v.a.elem <= SIM_X_REF ? kind_name (&(sim_xtype) { .kind = v.a.elem }) : "another type");
  if (!v.a.dims)
    return NULL;
  if (!v.a.bounds || !v.a.data)
    sim_error ("%s: the array has no bounds or no elements", what);
  memcpy (bounds, v.a.bounds, 2 * v.a.dims * sizeof *bounds);
  arr = sim_array_new ((uint32_t) elem_size (v.a.elem), SIM_ELEM_PLAIN, v.a.dims, bounds);
  memcpy (arr->data, v.a.data, (size_t) arr->count * arr->elem_size);
  return arr;
}

/* The object a handle holds, which must be of class cls if given.  */
static sim_object *
object_of (sim_handle h, const sim_class *cls, const char *what)
{
  sim_object *o = sim_handle_get (h);
  if (o && cls && !sim_in (o, cls))
    sim_error ("%s must be an object of class %s, not %s", what, cls->name, o->cls->name);
  return o;
}

/* An argument for a parameter of type t, as the thunks take it.  */
static sim_callarg
in_value (const sim_xproc *p, uint32_t k, sim_value v)
{
  const sim_xparam *par = &p->params[k];
  sim_callarg a;
  char what[256];
  memset (&a, 0, sizeof a);
  if (v.kind != par->type.kind)
    sim_error ("%s: parameter %s is %s, not %s", p->name, par->name,
	       kind_name (&par->type), v.kind <= SIM_X_REF ? kind_name (&(sim_xtype) { .kind = v.kind }) : "another type");
  snprintf (what, sizeof what, "%s: parameter %s", p->name, par->name);
  switch (v.kind)
    {
    case SIM_X_INT: a.i = v.i; break;
    case SIM_X_REAL: a.r = v.r; break;
    case SIM_X_BOOL: a.b = v.b; break;
    case SIM_X_CHAR: a.c = v.c; break;
    case SIM_X_TEXT: a.t = sim_cstr_text (v.t); break;
    case SIM_X_ARRAY: a.p = make_array (what, &par->type, v); break;
    default: a.p = object_of (v.h, par->type.cls, what); break;
    }
  return a;
}

static sim_value
out_value (const sim_xtype *t, sim_callarg r)
{
  switch (t->kind)
    {
    case SIM_X_INT: return sim_int_value (r.i);
    case SIM_X_REAL: return sim_real_value (r.r);
    case SIM_X_BOOL: return sim_bool_value (r.b);
    case SIM_X_CHAR: return sim_char_value (r.c);
    case SIM_X_TEXT: return sim_text_value (r.t.obj ? sim_text_cstr_or_null (r.t) : NULL);
    case SIM_X_REF: return sim_ref_value (sim_handle_new (r.p));
    default: return (sim_value) { .kind = SIM_X_VOID };
    }
}

/* Calls p with self and the arguments.  */
static sim_value
invoke (sim_runtime *rt, const sim_xproc *p, sim_object *self, const sim_value *args, unsigned n)
{
  sim_callarg a[n ? n : 1], r;
  struct sim_pos pos = sim_pos;
  void (*fn) (void) = p ? p->fn : NULL;
  sim_check_owner (rt, "the runtime");
  if (!p)
    sim_error ("no such procedure to call");
  if (n != p->nparams)
    sim_error ("%s takes %u parameters, not %u", p->name, (unsigned) p->nparams, n);
  for (uint32_t k = 0; k < p->nparams; k++)
    if (!passable_in (&p->params[k].type) || p->params[k].mode == SIM_X_NAME)
      sim_error ("%s: parameter %s, of %s%s, cannot be passed from C yet", p->name,
		 p->params[k].name, p->params[k].mode == SIM_X_NAME ? "a name parameter of type " : "type ",
		 kind_name (&p->params[k].type));
  if (!passable (&p->result))
    sim_error ("%s: its result, of type %s, cannot be returned to C yet", p->name, kind_name (&p->result));
  if (!p->thunk)
    sim_error ("%s cannot be called from C", p->name);
  for (uint32_t k = 0; k < n; k++)
    a[k] = in_value (p, k, args[k]);
  if (p->slot >= 0)
    fn = sim_virtual (self, (uint32_t) p->slot);
  memset (&r, 0, sizeof r);
  p->thunk (fn, self, a, &r);
  sim_pos = pos;
  /* An array passed by reference is the caller's: it sees what the call did.  */
  for (uint32_t k = 0; k < n; k++)
    if (p->params[k].type.kind == SIM_X_ARRAY && p->params[k].mode != SIM_X_VALUE && a[k].p)
      {
	sim_array *arr = a[k].p;
	memcpy (args[k].a.data, arr->data, (size_t) arr->count * arr->elem_size);
      }
  return out_value (&p->result, r);
}

sim_handle
sim_create_instance (sim_runtime *rt, const sim_xclass *c, const sim_value *args, unsigned n)
{
  sim_value r;
  if (!c)
    sim_error ("no such class to make an instance of");
  r = invoke (rt, c->ctor, NULL, args, n);
  return r.h;
}

sim_value
sim_call_method (sim_runtime *rt, sim_handle obj, const sim_xproc *m, const sim_value *args, unsigned n)
{
  sim_object *o;
  sim_check_owner (rt, "the runtime");
  if (!m)
    sim_error ("no such method to call");
  o = sim_chk (object_of (obj, m->cls, m->name));
  return invoke (rt, m, o, args, n);
}

sim_value
sim_call_proc (sim_runtime *rt, const sim_xproc *p, const sim_value *args, unsigned n)
{
  return invoke (rt, p, NULL, args, n);
}

/* ---- Attributes ---------------------------------------------------------- */

sim_value
sim_get_attr (sim_runtime *rt, sim_handle obj, const sim_xattr *a)
{
  sim_object *o;
  char *at;
  sim_check_owner (rt, "the runtime");
  if (!a)
    sim_error ("no such attribute to read");
  o = sim_chk (sim_handle_get (obj));
  at = (char *) o + a->offset;
  switch (a->type.kind)
    {
    case SIM_X_INT: return sim_int_value (*(sim_int *) at);
    case SIM_X_REAL: return sim_real_value (*(sim_real *) at);
    case SIM_X_BOOL: return sim_bool_value (*(bool *) at);
    case SIM_X_CHAR: return sim_char_value (*(sim_char *) at);
    case SIM_X_TEXT: return sim_text_value (sim_text_cstr_or_null (*(sim_text *) at));
    case SIM_X_REF: return sim_ref_value (sim_handle_new (*(sim_object **) at));
    case SIM_X_ARRAY:
      sim_error ("attribute %s, of type %s, is read with sim_get_attr_with", a->name, kind_name (&a->type));
    default:
      sim_error ("attribute %s, of type %s, cannot be read from C yet", a->name, kind_name (&a->type));
    }
}

void
sim_set_attr (sim_runtime *rt, sim_handle obj, const sim_xattr *a, sim_value v)
{
  sim_object *o;
  char *at;
  char what[256];
  sim_check_owner (rt, "the runtime");
  if (!a)
    sim_error ("no such attribute to assign");
  o = sim_chk (sim_handle_get (obj));
  at = (char *) o + a->offset;
  if (!passable_in (&a->type))
    sim_error ("attribute %s, of type %s, cannot be assigned from C yet", a->name, kind_name (&a->type));
  if (v.kind != a->type.kind)
    sim_error ("attribute %s is %s, not %s", a->name, kind_name (&a->type),
	       v.kind <= SIM_X_REF ? kind_name (&(sim_xtype) { .kind = v.kind }) : "another type");
  snprintf (what, sizeof what, "attribute %s", a->name);
  switch (v.kind)
    {
    case SIM_X_INT: *(sim_int *) at = v.i; break;
    case SIM_X_REAL: *(sim_real *) at = v.r; break;
    case SIM_X_BOOL: *(bool *) at = v.b; break;
    case SIM_X_CHAR: *(sim_char *) at = v.c; break;
    case SIM_X_TEXT: *(sim_text *) at = sim_cstr_text (v.t); break;
    case SIM_X_ARRAY: *(sim_array **) at = make_array (what, &a->type, v); break;
    default: *(sim_object **) at = object_of (v.h, a->type.cls, what); break;
    }
}

/* ---- With argument lists and results ------------------------------------- */

sim_handle
sim_create_instance_with (sim_runtime *rt, const sim_xclass *c, const sim_arglist *args)
{
  return sim_create_instance (rt, c, args->v, args->n);
}

void
sim_call_method_with (sim_runtime *rt, sim_handle obj, const sim_xproc *m, const sim_arglist *args,
		      sim_result *result)
{
  result_set (result, sim_call_method (rt, obj, m, args->v, args->n));
}

void
sim_call_proc_with (sim_runtime *rt, const sim_xproc *p, const sim_arglist *args, sim_result *result)
{
  result_set (result, sim_call_proc (rt, p, args->v, args->n));
}

void
sim_get_attr_with (sim_runtime *rt, sim_handle obj, const sim_xattr *a, sim_result *result)
{
  if (a && a->type.kind == SIM_X_ARRAY)
    {
      sim_object *o;
      sim_check_owner (rt, "the runtime");
      o = sim_chk (sim_handle_get (obj));
      if (!passable_in (&a->type))
	sim_error ("attribute %s, of type %s, cannot be read from C yet", a->name, kind_name (&a->type));
      result_set_array (result, a->type.elem->kind, *(sim_array **) ((char *) o + a->offset));
      return;
    }
  result_set (result, sim_get_attr (rt, obj, a));
}

void
sim_set_attr_with (sim_runtime *rt, sim_handle obj, const sim_xattr *a, const sim_arglist *value)
{
  if (value->n != 1)
    sim_error ("assigning an attribute takes one value, not %u", value->n);
  sim_set_attr (rt, obj, a, value->v[0]);
}
