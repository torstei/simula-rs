/* A C program that loads Simula modules as shared objects, which register
   themselves, and starts runtimes that find them.  */
#include <dlfcn.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "sim-lookup.h"

static void
need (void *p, const char *what)
{
  if (!p)
    {
      printf ("%s: %s\n", what, dlerror ());
      exit (1);
    }
}

/* A runtime started by the registry finds what was loaded before and
   after it.  */
static void
show (sim_runtime *rt, const char *label)
{
  const sim_xproc *twice = sim_find_proc (rt, "twice");
  const sim_xproc *isum = sim_find_proc (rt, "isum");
  printf ("%s: twice %s, isum %s", label, twice ? "found" : "none", isum ? "found" : "none");
  if (twice)
    printf (", twice(21) = %ld", (long) sim_call_proc (rt, twice, (sim_value[]) { sim_int_value (21) }, 1).i);
  printf ("\n");
}

static void *
registry_thread (void *arg)
{
  sim_runtime *rt = sim_start (0, NULL);
  show (rt, arg);
  sim_stop ();
  return NULL;
}

/* Only the modules in a list the caller owns.  */
static const sim_module *fixed[3];

static void *
fixed_thread (void *arg)
{
  sim_runtime *rt = sim_start_with (0, NULL, sim_modules_array (fixed));
  show (rt, arg);
  sim_stop ();
  return NULL;
}

/* The registry's modules except one, by name.  */
static const sim_module *
without_vectors (void *ctx, unsigned i)
{
  sim_module_provider all = sim_default_modules ();
  (void) ctx;
  for (unsigned k = 0;; k++)
    {
      const sim_module *m = all.nth (all.ctx, k);
      if (!m)
	return NULL;
      if (strcmp (m->name, "vectors") == 0)
	continue;
      if (i-- == 0)
	return m;
    }
}

static void *
filtered_thread (void *arg)
{
  sim_runtime *rt = sim_start_with (0, NULL, ((sim_module_provider) { without_vectors, NULL }));
  show (rt, arg);
  sim_stop ();
  return NULL;
}

static void
on_thread (void *(*fn) (void *), const char *label)
{
  pthread_t t;
  pthread_create (&t, NULL, fn, (void *) label);
  pthread_join (t, NULL);
}

int
main (void)
{
  sim_runtime *rt = sim_start (0, NULL);
  show (rt, "before loading");
  on_thread (registry_thread, "thread before loading");

  void *zoo = dlopen ("./zoo.so", RTLD_NOW | RTLD_GLOBAL);
  need (zoo, "zoo.so");
  show (rt, "after zoo");
  on_thread (registry_thread, "thread after zoo");

  void *vectors = dlopen ("./vectors.so", RTLD_NOW | RTLD_GLOBAL);
  need (vectors, "vectors.so");
  show (rt, "after vectors");
  on_thread (registry_thread, "thread after vectors");

  fixed[0] = dlsym (zoo, "zoo__module");
  need ((void *) fixed[0], "zoo__module");
  on_thread (fixed_thread, "thread with only zoo");
  on_thread (filtered_thread, "thread without vectors");

  /* A runtime's own modules are found before the provider's.  */
  sim_runtime_add_module (rt, dlsym (vectors, "vectors__module"));
  show (rt, "added again");
  sim_stop ();
  return 0;
}
