/* switch-x86_64.S -- coroutine stack switching for x86-64, System V ABI
   (Linux, the BSDs, macOS).
   Copyright (C) 2026 Torstein Tauno Svendsen
   SPDX-License-Identifier: GPL-2.0-or-later WITH GCC-exception-2.0
   See EXCEPTION in this directory, and docs/porting.md for the contract.

   A suspended context's stack, from its saved stack pointer upwards:

     sp+0   MXCSR (4 bytes), x87 control word (2 bytes), padding
     sp+8   r15
     sp+16  r14
     sp+24  r13
     sp+32  r12
     sp+40  rbx
     sp+48  rbp
     sp+56  return address

   These are the registers the ABI makes callee-saved; everything else the
   C caller of sim_ctx_switch already assumes clobbered.  */

	.text

/* void sim_ctx_switch (void **save, void *to)
   Saves the current context on its stack, stores its stack pointer in
   *save, and continues the context whose stack pointer is to.  */
FUNC(sim_ctx_switch)
	.cfi_startproc
	pushq	%rbp
	pushq	%rbx
	pushq	%r12
	pushq	%r13
	pushq	%r14
	pushq	%r15
	subq	$8, %rsp
	stmxcsr	(%rsp)
	fnstcw	4(%rsp)
	movq	%rsp, (%rdi)
	movq	%rsi, %rsp
	ldmxcsr	(%rsp)
	fldcw	4(%rsp)
	addq	$8, %rsp
	popq	%r15
	popq	%r14
	popq	%r13
	popq	%r12
	popq	%rbx
	popq	%rbp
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
	andq	$-16, %rdi
	leaq	-64(%rdi), %rax
	leaq	SYM(sim_ctx_start)(%rip), %rcx
	movq	%rcx, 56(%rax)		/* return address: the trampoline */
	movq	$0, 48(%rax)		/* rbp: ends the frame chain */
	movq	$0, 40(%rax)		/* rbx */
	movq	%rsi, 32(%rax)		/* r12: entry */
	movq	%rdx, 24(%rax)		/* r13: arg */
	movq	$0, 16(%rax)		/* r14 */
	movq	$0, 8(%rax)		/* r15 */
	stmxcsr	(%rax)
	fnstcw	4(%rax)
	ret
	.cfi_endproc
END(sim_ctx_init)

/* The first code a new context runs, entered by sim_ctx_switch's ret with
   the stack pointer 16-byte aligned, as a call instruction expects.  */
FUNC(sim_ctx_start)
	.cfi_startproc
	.cfi_undefined	%rip		/* nothing to unwind to */
	movq	%r13, %rdi
	callq	*%r12
	ud2
	.cfi_endproc
END(sim_ctx_start)
