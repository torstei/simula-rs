/* switch-aarch64.S -- coroutine stack switching for AArch64, AAPCS64
   (Linux, the BSDs, macOS).
   Copyright (C) 2026 Torstein Tauno Svendsen
   SPDX-License-Identifier: GPL-2.0-or-later WITH GCC-exception-2.0
   See EXCEPTION in this directory, and docs/porting.md for the contract.

   A suspended context's stack, from its saved stack pointer upwards:

     sp+0    x19, x20
     sp+16   x21, x22
     sp+32   x23, x24
     sp+48   x25, x26
     sp+64   x27, x28
     sp+80   x29 (frame pointer), x30 (return address)
     sp+96   d8, d9
     sp+112  d10, d11
     sp+128  d12, d13
     sp+144  d14, d15
     sp+160  FPCR, padding to keep sp 16-byte aligned

   These are the registers the ABI makes callee-saved (of v8-v15 only the
   low 64 bits are); everything else the C caller of sim_ctx_switch
   already assumes clobbered.  */

	.text

/* void sim_ctx_switch (void **save, void *to)
   Saves the current context on its stack, stores its stack pointer in
   *save, and continues the context whose stack pointer is to.  */
FUNC(sim_ctx_switch)
	.cfi_startproc
	sub	sp, sp, #176
	stp	x19, x20, [sp, #0]
	stp	x21, x22, [sp, #16]
	stp	x23, x24, [sp, #32]
	stp	x25, x26, [sp, #48]
	stp	x27, x28, [sp, #64]
	stp	x29, x30, [sp, #80]
	stp	d8, d9, [sp, #96]
	stp	d10, d11, [sp, #112]
	stp	d12, d13, [sp, #128]
	stp	d14, d15, [sp, #144]
	mrs	x9, fpcr
	str	x9, [sp, #160]
	mov	x9, sp
	str	x9, [x0]
	mov	sp, x1
	ldp	x19, x20, [sp, #0]
	ldp	x21, x22, [sp, #16]
	ldp	x23, x24, [sp, #32]
	ldp	x25, x26, [sp, #48]
	ldp	x27, x28, [sp, #64]
	ldp	x29, x30, [sp, #80]
	ldp	d8, d9, [sp, #96]
	ldp	d10, d11, [sp, #112]
	ldp	d12, d13, [sp, #128]
	ldp	d14, d15, [sp, #144]
	ldr	x9, [sp, #160]
	msr	fpcr, x9
	add	sp, sp, #176
	ret
	.cfi_endproc
END(sim_ctx_switch)

/* void *sim_ctx_init (void *top, void (*entry) (void *), void *arg)
   Builds a suspended context at the top of a fresh stack and returns its
   stack pointer.  Switching to it runs entry (arg) on that stack; entry
   must never return.  The floating-point control state is copied from
   the caller.  */
FUNC(sim_ctx_init)
	.cfi_startproc
	and	x0, x0, #~15
	sub	x0, x0, #176
	stp	x1, x2, [x0, #0]	/* x19: entry, x20: arg */
	stp	xzr, xzr, [x0, #16]
	stp	xzr, xzr, [x0, #32]
	stp	xzr, xzr, [x0, #48]
	stp	xzr, xzr, [x0, #64]
	adr	x9, SYM(sim_ctx_start)
	stp	xzr, x9, [x0, #80]	/* x29: ends the frame chain, x30: the trampoline */
	stp	xzr, xzr, [x0, #96]
	stp	xzr, xzr, [x0, #112]
	stp	xzr, xzr, [x0, #128]
	stp	xzr, xzr, [x0, #144]
	mrs	x9, fpcr
	stp	x9, xzr, [x0, #160]
	ret
	.cfi_endproc
END(sim_ctx_init)

/* The first code a new context runs, entered by sim_ctx_switch's ret.  */
FUNC(sim_ctx_start)
	.cfi_startproc
	.cfi_undefined	x30		/* nothing to unwind to */
	mov	x0, x20
	blr	x19
	brk	#0
	.cfi_endproc
END(sim_ctx_start)
