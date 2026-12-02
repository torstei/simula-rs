/* gc.c -- the garbage collector: mark and sweep, never moving a block.
   Copyright (C) 2026 Torstein Tauno Svendsen
   SPDX-License-Identifier: GPL-2.0-or-later WITH GCC-exception-2.0
   See EXCEPTION in this directory.

   Blocks on the heap are scanned precisely: each carries a header telling
   its kind and, for objects and frames, the offsets of its references.
   Stacks and registers are scanned conservatively: any word that points
   into a block keeps it alive.  The stacks scanned are the running one,
   the program's own, and those of components reachable from them, so an
   unreachable detached object is collected together with its stack.

   Small blocks come from 64 KiB chunks, one size class per chunk, with a
   bitmap each for blocks in use and blocks marked.  Large blocks have a
   mapping of their own, also chunk-aligned.  A hash table maps every
   chunk-sized piece of the heap to its chunk, which is how a word found on
   a stack is recognised as a pointer.  */

#include "simrt-int.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <pthread.h>
#include <time.h>

#define CHUNK_BITS 16
#define CHUNK ((size_t) 1 << CHUNK_BITS)
#define MAX_BLOCKS (CHUNK / 32)
#define FIRST_BLOCK 2048	/* the chunk header fits below */
#define LARGE (2048 + 1)	/* blocks this big get a mapping of their own */
#define MIN_THRESHOLD ((size_t) 4 << 20)
/* What a component's stack counts towards the next collection: its pages
   in use, roughly, and the mapping itself, a limited resource.  */
#define STACK_CHARGE ((size_t) 32 << 10)

/* Before each block's contents.  */
typedef struct
{
  uint32_t kind;		/* enum sim_gc_kind */
  uint32_t size;		/* of the contents */
  union
  {
    const uint32_t *refs;	/* SIM_GC_REFS, SIM_GC_OBJECT */
    uint64_t align;
  };
} header;

typedef struct chunk
{
  uint32_t block;		/* block size, header included; 0 if large */
  uint32_t nblocks;
  size_t map_size;		/* of a large block's mapping */
  struct chunk *next;		/* every chunk, in a list */
  uint8_t used[MAX_BLOCKS / 8];
  uint8_t mark[MAX_BLOCKS / 8];
} chunk;

static const uint32_t block_sizes[] = {
  32, 48, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 512,
  640, 768, 896, 1024, 1280, 1536, 1792, 2048
};
#define NCLASSES (sizeof block_sizes / sizeof block_sizes[0])

/* Settings from the environment, read once for the process.  */
static int stress = -1;		/* collect before every allocation */
static bool stats;

/* ---- Chunk table ------------------------------------------------------- */

typedef struct
{
  uintptr_t key;		/* address >> CHUNK_BITS; 0 empty, 1 deleted */
  chunk *c;
} entry;

/* One runtime's heap.  */
struct gc_state
{
  void *free_list[NCLASSES];	/* free blocks, linked through them */
  chunk *chunks;
  uintptr_t heap_lo, heap_hi;
  size_t allocated;		/* bytes since the last collection */
  size_t threshold;
  size_t heap_live;		/* bytes in use after the last collection */
  unsigned collections;
  double gc_seconds;
  entry *table;
  size_t table_cap, table_n;
  header **mark_stack;
  size_t mark_n, mark_cap;
};

static void
sim_gc_configure (void)
{
  const char *s = getenv ("SIMULA_GC_STRESS");
  stress = s && *s && *s != '0';
  s = getenv ("SIMULA_GC_STATS");
  stats = s && *s && *s != '0';
}

struct gc_state *
sim_gc_new (void)
{
  static pthread_once_t once = PTHREAD_ONCE_INIT;
  struct gc_state *g = calloc (1, sizeof *g);
  if (!g)
    sim_error ("out of memory");
  g->heap_lo = UINTPTR_MAX;
  g->threshold = MIN_THRESHOLD;
  pthread_once (&once, sim_gc_configure);
  return g;
}

#define G (sim_rt->gc)
#define free_list (G->free_list)
#define chunks (G->chunks)
#define heap_lo (G->heap_lo)
#define heap_hi (G->heap_hi)
#define allocated (G->allocated)
#define threshold (G->threshold)
#define heap_live (G->heap_live)
#define collections (G->collections)
#define gc_seconds (G->gc_seconds)
#define table (G->table)
#define table_cap (G->table_cap)
#define table_n (G->table_n)
#define mark_stack (G->mark_stack)
#define mark_n (G->mark_n)
#define mark_cap (G->mark_cap)


static size_t
slot (uintptr_t key)
{
  return (size_t) ((key * 0x9E3779B97F4A7C15ull) >> 20) & (table_cap - 1);
}

static void table_put (uintptr_t key, chunk *c);

static void
table_grow (void)
{
  entry *old = table;
  size_t old_cap = table_cap;
  table_cap = table_cap ? table_cap * 2 : 1024;
  table = calloc (table_cap, sizeof *table);
  if (!table)
    sim_error ("out of memory");
  table_n = 0;
  for (size_t i = 0; i < old_cap; i++)
    if (old[i].key > 1)
      table_put (old[i].key, old[i].c);
  free (old);
}

static void
table_put (uintptr_t key, chunk *c)
{
  if (2 * (table_n + 1) > table_cap)
    table_grow ();
  size_t i = slot (key);
  while (table[i].key > 1)
    i = (i + 1) & (table_cap - 1);
  table[i].key = key;
  table[i].c = c;
  table_n++;
}

static chunk *
table_get (uintptr_t key)
{
  if (!table_cap)
    return NULL;
  size_t i = slot (key);
  while (table[i].key)
    {
      if (table[i].key == key)
	return table[i].c;
      i = (i + 1) & (table_cap - 1);
    }
  return NULL;
}

static void
table_remove (uintptr_t key)
{
  size_t i = slot (key);
  while (table[i].key)
    {
      if (table[i].key == key)
	{
	  table[i].key = 1;
	  return;
	}
      i = (i + 1) & (table_cap - 1);
    }
}

/* ---- Chunks and blocks ------------------------------------------------- */

static bool
bit (const uint8_t *map, size_t i)
{
  return map[i / 8] & (1u << (i % 8));
}

static void
set_bit (uint8_t *map, size_t i)
{
  map[i / 8] |= (uint8_t) (1u << (i % 8));
}

static void
clear_bit (uint8_t *map, size_t i)
{
  map[i / 8] &= (uint8_t) ~(1u << (i % 8));
}

/* A chunk-aligned mapping of `size` bytes, a multiple of CHUNK.  */
static void *
map_chunks (size_t size)
{
  char *p = mmap (NULL, size + CHUNK, PROT_READ | PROT_WRITE,
		  MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
  if (p == MAP_FAILED)
    sim_error ("out of memory");
  uintptr_t a = ((uintptr_t) p + CHUNK - 1) & ~(uintptr_t) (CHUNK - 1);
  if ((char *) a > p)
    munmap (p, (char *) a - p);
  if ((char *) a + size < p + size + CHUNK)
    munmap ((char *) a + size, p + size + CHUNK - ((char *) a + size));
  if (a < heap_lo)
    heap_lo = a;
  if (a + size > heap_hi)
    heap_hi = a + size;
  return (void *) a;
}

static void
new_chunk (size_t k)
{
  chunk *c = map_chunks (CHUNK);
  c->block = block_sizes[k];
  c->nblocks = (uint32_t) ((CHUNK - FIRST_BLOCK) / c->block);
  c->next = chunks;
  chunks = c;
  table_put ((uintptr_t) c >> CHUNK_BITS, c);
  for (uint32_t i = c->nblocks; i-- > 0;)
    {
      void **b = (void **) ((char *) c + FIRST_BLOCK + (size_t) i * c->block);
      *b = free_list[k];
      free_list[k] = b;
    }
}

/* The header of the block in use that p points into, if any, and its
   chunk and index there.  */
static header *
find (uintptr_t p, chunk **cp, size_t *ip)
{
  if (p < heap_lo || p >= heap_hi)
    return NULL;
  chunk *c = table_get (p >> CHUNK_BITS);
  if (!c)
    return NULL;
  uintptr_t first = (uintptr_t) c + FIRST_BLOCK;
  if (p < first)
    return NULL;
  size_t i;
  if (c->block)
    {
      i = (p - first) / c->block;
      if (i >= c->nblocks)
	return NULL;
    }
  else
    {
      if (p >= (uintptr_t) c + c->map_size)
	return NULL;
      i = 0;
    }
  if (!bit (c->used, i))
    return NULL;
  *cp = c;
  *ip = i;
  return (header *) (first + i * c->block);
}

/* ---- Marking ----------------------------------------------------------- */


static void
mark (const void *p)
{
  chunk *c;
  size_t i;
  header *h = find ((uintptr_t) p, &c, &i);
  if (!h || bit (c->mark, i))
    return;
  set_bit (c->mark, i);
  if (h->kind == SIM_GC_PLAIN)
    return;
  if (mark_n == mark_cap)
    {
      mark_cap = mark_cap ? 2 * mark_cap : 4096;
      mark_stack = realloc (mark_stack, mark_cap * sizeof *mark_stack);
      if (!mark_stack)
	sim_error ("out of memory");
    }
  mark_stack[mark_n++] = h;
}

/* Every word in [lo, hi), as a possible pointer.  */
static void
mark_range (const void *lo, const void *hi)
{
  uintptr_t a = ((uintptr_t) lo + sizeof (void *) - 1) & ~(uintptr_t) (sizeof (void *) - 1);
  for (; a + sizeof (void *) <= (uintptr_t) hi; a += sizeof (void *))
    mark (*(void *const *) a);
}

static void
mark_refs (const char *base, const uint32_t *refs)
{
  if (refs)
    for (; *refs != SIM_REFS_END; refs++)
      mark (*(void *const *) (base + *refs));
}

static void
scan (header *h)
{
  char *p = (char *) (h + 1);
  switch (h->kind)
    {
    case SIM_GC_REFS:
      mark_refs (p, h->refs);
      break;
    case SIM_GC_OBJECT:
      {
	sim_object *o = (sim_object *) p;
	mark (o->outer);
	mark (o->comp);
	mark_refs (p, h->refs);
	break;
      }
    case SIM_GC_ARRAY:
      {
	sim_array *a = (sim_array *) p;
	if (a->kind == SIM_ELEM_REF)
	  for (sim_int k = 0; k < a->count; k++)
	    mark (((void **) a->data)[k]);
	else if (a->kind == SIM_ELEM_TEXT)
	  for (sim_int k = 0; k < a->count; k++)
	    mark (((sim_text *) a->data)[k].obj);
	break;
      }
    case SIM_GC_WORDS:
      mark_range (p, p + h->size);
      break;
    case SIM_GC_COMPONENT:
      {
	struct sim_component *c = (struct sim_component *) p;
	mark (c->ctx.owner);
	mark (c->rp);
	mark (c->ret);
	mark (c->sys);
	/* The running context's stack is scanned from the current stack
	   pointer instead.  */
	if (&c->ctx != sim_cur && c->ctx.stack)
	  mark_range (c->ctx.sp, (char *) c->ctx.stack + c->ctx.size);
	break;
      }
    }
}

/* The running stack, from a frame below mark_roots, whose frame holds the
   registers.  */
static __attribute__ ((noinline)) void
mark_running_stack (void)
{
  volatile char here;
  const void *hi = sim_cur == &sim_main_ctx
    ? sim_main_stack_top : (char *) sim_cur->stack + sim_cur->size;
  mark_range ((const void *) &here, hi);
}

static void
mark_roots (void)
{
  /* Saves every callee-saved register in this frame, where the scan of
     the running stack finds them.  (setjmp would not do: some C libraries
     store registers in a jmp_buf mangled.)  */
  __builtin_unwind_init ();
  mark_running_stack ();
  if (sim_cur != &sim_main_ctx)
    {
      mark_range (sim_main_ctx.sp, sim_main_stack_top);
      mark (sim_cur);
    }
  mark (sim_program_system.operating);
  mark (sim_program_system.main_rp);
  mark (sim_goto_target.frame);
  mark (sim_sysin ());
  mark (sim_sysout ());
  for (struct cim_callback_s *cb = sim_callbacks; cb; cb = cb->next)
    mark (cb->proc.env);
  for (struct sim_handle_s *h = sim_handles; h; h = h->next)
    mark (h->obj);
}

/* ---- Sweeping ---------------------------------------------------------- */

static void
finalize (header *h)
{
  if (h->kind == SIM_GC_COMPONENT)
    sim_release_stack (&((struct sim_component *) (h + 1))->ctx);
}

static void
sweep (void)
{
  memset (free_list, 0, sizeof free_list);
  heap_live = 0;
  chunk **link = &chunks;
  while (*link)
    {
      chunk *c = *link;
      if (!c->block)
	{
	  header *h = (header *) ((char *) c + FIRST_BLOCK);
	  if (bit (c->mark, 0))
	    {
	      clear_bit (c->mark, 0);
	      heap_live += c->map_size;
	      link = &c->next;
	      continue;
	    }
	  finalize (h);
	  *link = c->next;
	  for (size_t off = 0; off < c->map_size; off += CHUNK)
	    table_remove (((uintptr_t) c + off) >> CHUNK_BITS);
	  munmap (c, c->map_size);
	  continue;
	}
      size_t k = 0;
      while (block_sizes[k] != c->block)
	k++;
      for (uint32_t i = c->nblocks; i-- > 0;)
	{
	  header *h = (header *) ((char *) c + FIRST_BLOCK + (size_t) i * c->block);
	  if (bit (c->used, i))
	    {
	      if (bit (c->mark, i))
		{
		  heap_live += c->block;
		  continue;
		}
	      finalize (h);
	      clear_bit (c->used, i);
	    }
	  *(void **) h = free_list[k];
	  free_list[k] = h;
	}
      memset (c->mark, 0, sizeof c->mark);
      link = &c->next;
    }
}

static void
collect (void)
{
  clock_t start = clock ();
  mark_roots ();
  while (mark_n)
    scan (mark_stack[--mark_n]);
  sweep ();
  allocated = 0;
  threshold = heap_live > MIN_THRESHOLD ? heap_live : MIN_THRESHOLD;
  collections++;
  gc_seconds += (double) (clock () - start) / CLOCKS_PER_SEC;
  if (stats)
    fprintf (stderr, "[gc %u: %zu KiB in use]\n", collections, heap_live / 1024);
}

void
sim_gc_report (void)
{
  if (stats && sim_rt && sim_rt->gc)
    fprintf (stderr, "[gc: %u collections in %.3f s]\n", collections, gc_seconds);
}

/* Frees the heap of the runtime this thread works in, and the state.  */
void
sim_gc_free (struct gc_state *g)
{
  (void) g;
  /* Nothing is marked, so the sweep finalizes and releases every block.  */
  sweep ();
  while (chunks)
    {
      chunk *c = chunks;
      chunks = c->next;
      munmap (c, CHUNK);
    }
  free (table);
  free (mark_stack);
  free (G);
  G = NULL;
}

void *
sim_gc_alloc (size_t size, enum sim_gc_kind kind, const uint32_t *refs)
{
  size_t need = sizeof (header) + size;
  header *h;
  if (stress || allocated >= threshold)
    collect ();
  if (need < LARGE)
    {
      size_t k = 0;
      while (block_sizes[k] < need)
	k++;
      if (!free_list[k])
	new_chunk (k);
      h = free_list[k];
      free_list[k] = *(void **) h;
      chunk *c = (chunk *) ((uintptr_t) h & ~(uintptr_t) (CHUNK - 1));
      set_bit (c->used, ((uintptr_t) h - (uintptr_t) c - FIRST_BLOCK) / c->block);
      memset (h, 0, block_sizes[k]);
      allocated += block_sizes[k];
    }
  else
    {
      size_t map = (FIRST_BLOCK + need + CHUNK - 1) & ~(CHUNK - 1);
      chunk *c = map_chunks (map);
      c->block = 0;
      c->nblocks = 1;
      c->map_size = map;
      c->next = chunks;
      chunks = c;
      set_bit (c->used, 0);
      for (size_t off = 0; off < map; off += CHUNK)
	table_put (((uintptr_t) c + off) >> CHUNK_BITS, c);
      h = (header *) ((char *) c + FIRST_BLOCK);
      allocated += map;
    }
  if (kind == SIM_GC_COMPONENT)
    allocated += STACK_CHARGE;
  h->kind = kind;
  h->size = (uint32_t) size;
  h->refs = refs;
  return h + 1;
}
