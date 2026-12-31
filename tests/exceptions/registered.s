# Two functions with `try`, in the way of the compiler of Microsoft for x86: the
# code of each `catch` is inside the function, and uses its frame directly. This
# compiler only runs on Windows, so its code is written here.

.intel_syntax noprefix

# `push` of an address, which the assembler would write in one byte.
.macro give place
    .byte 0x68
    .long \place
.endm

.text

.globl _main
_main:
    push ebp
    mov ebp, esp
    mov eax, dword ptr [ebp + 8]
    push eax
    call several
    add esp, 4
    push eax
    call turns
    add esp, 4
    pop ebp
    ret

check:
    push ebp
    mov ebp, esp
    push ecx
    cmp dword ptr [ebp + 8], 2
    jne 1f
    mov dword ptr [ebp - 4], 42
    give thrown
    lea eax, [ebp - 4]
    push eax
    call __CxxThrowException@8
1:  mov ecx, dword ptr [ebp + 8]
    push ecx
    give checked
    call _printf
    add esp, 8
    mov esp, ebp
    pop ebp
    ret

several:
    push ebp
    mov ebp, esp
    push -1
    give several_handler
    mov eax, dword ptr fs:[0]
    push eax
    push ecx
    sub esp, 8
    push ebx
    push esi
    push edi
    mov eax, dword ptr [cookie]
    xor eax, ebp
    push eax
    lea eax, [ebp - 12]
    mov dword ptr fs:[0], eax
    mov dword ptr [ebp - 16], esp
    mov dword ptr [ebp - 4], 0
    mov eax, dword ptr [ebp + 8]
    push eax
    call check
    add esp, 4
    mov dword ptr [ebp - 24], 0
    jmp several_end
several_number:
    mov ecx, dword ptr [ebp - 20]
    push ecx
    give number
    call _printf
    add esp, 8
    mov dword ptr [ebp - 24], 2
    mov eax, offset several_on
    ret
several_others:
    give others
    call _puts
    add esp, 4
    mov dword ptr [ebp - 24], 4
    mov eax, offset several_on
    ret
several_on:
several_end:
    mov dword ptr [ebp - 4], -1
    mov eax, dword ptr [ebp - 24]
    mov ecx, dword ptr [ebp - 12]
    mov dword ptr fs:[0], ecx
    pop ecx
    pop edi
    pop esi
    pop ebx
    mov esp, ebp
    pop ebp
    ret

# A loop that goes on after the `catch`. The state has only one byte to change.
turns:
    push ebp
    mov ebp, esp
    push -1
    give turns_handler
    mov eax, dword ptr fs:[0]
    push eax
    push ecx
    sub esp, 8
    push ebx
    push esi
    push edi
    lea eax, [ebp - 12]
    mov dword ptr fs:[0], eax
    mov dword ptr [ebp - 16], esp
    mov dword ptr [ebp - 20], 0
    mov dword ptr [ebp - 24], 0
1:  mov eax, dword ptr [ebp - 24]
    cmp eax, dword ptr [ebp + 8]
    jge 2f
    mov dword ptr [ebp - 4], 0
    mov byte ptr [ebp - 4], 1
    push eax
    call check
    add esp, 4
    mov byte ptr [ebp - 4], 0
    jmp turns_on
turns_all:
    mov eax, dword ptr [ebp - 20]
    add eax, 1
    mov dword ptr [ebp - 20], eax
    mov eax, offset turns_on
    ret
turns_on:
    mov dword ptr [ebp - 4], -1
    mov eax, dword ptr [ebp - 24]
    add eax, 1
    mov dword ptr [ebp - 24], eax
    jmp 1b
2:  mov eax, dword ptr [ebp - 20]
    mov ecx, dword ptr [ebp - 12]
    mov dword ptr fs:[0], ecx
    pop edi
    pop esi
    pop ebx
    mov esp, ebp
    pop ebp
    ret

several_handler:
    mov edx, dword ptr [esp + 8]
    lea eax, [edx + 12]
    mov ecx, dword ptr [edx - 28]
    xor ecx, eax
    call check_cookie
    mov eax, offset several_tables
    jmp ___CxxFrameHandler3

turns_handler:
    mov eax, offset turns_tables
    jmp ___CxxFrameHandler3

check_cookie:
    cmp ecx, dword ptr [cookie]
    jne 1f
    ret
1:  int3

.section .rdata,"dr"
.balign 4
several_tables: .long 0x19930522, 2, several_states, 1, several_tries, 0, 0, 0, 1
several_states: .long -1, 0, -1, 0
several_tries: .long 0, 0, 1, 2, several_catches
several_catches: .long 0, int_type, -20, several_number
    .long 0x40, 0, 0, several_others
turns_tables: .long 0x19930522, 3, turns_states, 1, turns_tries, 0, 0, 0, 1
turns_states: .long -1, 0, 0, 0, 0, 0
turns_tries: .long 1, 1, 2, 1, turns_catches
turns_catches: .long 0x40, 0, 0, turns_all
thrown: .long 0, 0, 0, thrown_types
thrown_types: .long 1, thrown_int
thrown_int: .long 1, int_type, 0, -1, 0, 4, 0
checked: .asciz "checked %d\n"
number: .asciz "number: %d\n"
others: .asciz "something else"

.data
.balign 4
cookie: .long 0xbb40e64e
int_type: .long 0, 0
    .asciz ".H"
