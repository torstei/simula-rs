/* lookup.c -- finding, making and calling Simula's classes and procedures
   by name from C.
   Copyright (C) 2026 Torstein Tauno Svendsen
   SPDX-License-Identifier: GPL-2.0-or-later WITH GCC-exception-2.0
   See EXCEPTION in this directory.  */

#include "simrt-int.h"
#include "sim-lookup.h"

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
    if (a->v[i].kind == SIM_X_TEXT)
      free ((char *) a->v[i].t);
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

sim_result *
sim_result_new (void)
{
  sim_result *r = calloc (1, sizeof *r);
  if (!r)
    sim_error ("out of memory");
  return r;
}

void
sim_result_free (sim_result *r)
{
  if (r)
    {
      free (r->text);
      free (r);
    }
}

/* The result takes v, whose text, if any, it now owns.  */
static void
result_set (sim_result *r, sim_value v)
{
  free (r->text);
  r->text = v.kind == SIM_X_TEXT ? (char *) v.t : NULL;
  r->v = v;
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
    case SIM_X_ARRAY: return "array";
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
  for (size_t i = 0; i < rt->nmodules; i++)
    {
      const sim_module *m = rt->modules[i];
      if (!module_is (m, name, mlen))
	continue;
      for (uint32_t k = 0; k < m->nclasses; k++)
	if (strcasecmp (m->classes[k].cls->name, n) == 0)
	  {
	    if (found)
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
  for (size_t i = 0; i < rt->nmodules; i++)
    {
      const sim_module *m = rt->modules[i];
      if (!module_is (m, name, mlen))
	continue;
      for (uint32_t k = 0; k < m->nprocs; k++)
	if (strcasecmp (m->procs[k].name, n) == 0)
	  {
	    if (found)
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
  for (size_t i = 0; i < rt->nmodules; i++)
    for (uint32_t k = 0; k < rt->modules[i]->nclasses; k++)
      if (rt->modules[i]->classes[k].cls == cls)
	return &rt->modules[i]->classes[k];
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
    if (!passable (&p->params[k].type) || p->params[k].mode == SIM_X_NAME)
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
  if (a->type.kind > SIM_X_REF)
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
  result_set (result, sim_get_attr (rt, obj, a));
}

void
sim_set_attr_with (sim_runtime *rt, sim_handle obj, const sim_xattr *a, const sim_arglist *value)
{
  if (value->n != 1)
    sim_error ("assigning an attribute takes one value, not %u", value->n);
  sim_set_attr (rt, obj, a, value->v[0]);
}
