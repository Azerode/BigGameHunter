#!/usr/bin/env python3
"""Writes src/decompile/syscalls.txt: the requests that a program can make to
Linux, by number, and how many values each one receives.

    python3 tools/syscalls.py > src/decompile/syscalls.txt

It reads the numbers in the headers of Linux for the three processors
(linux-libc-dev and linux-libc-dev-arm64-cross on Ubuntu). The headers do not
say how many values there are: they are listed here, from the manual."""

import re

COUNTS = {
    0: """getpid fork vfork sched_yield pause munlockall sync getuid getgid geteuid getegid getppid getpgrp setsid
        vhangup gettid inotify_init restart_syscall rt_sigreturn sigreturn getuid32 getgid32 geteuid32 getegid32
        sgetmask""",
    1: """close brk dup pipe alarm exit uname fsync fdatasync chdir fchdir rmdir unlink umask times getpgid getsid
        sysinfo setuid setgid setfsuid setfsgid personality mlockall chroot acct swapoff time io_destroy
        exit_group epoll_create mq_unlink unshare syncfs eventfd timer_getoverrun timer_delete set_tid_address
        setuid32 setgid32 setfsuid32 setfsgid32 oldolduname olduname stime umount nice ssetmask sigpending
        fchroot memfd_secret epoll_create1 adjtimex get_thread_area set_thread_area userfaultfd iopl shmdt
        pkey_free sched_get_priority_max sched_get_priority_min sched_getscheduler uselib _sysctl""",
    2: """munmap stat fstat lstat stat64 fstat64 lstat64 access nanosleep getitimer kill dup2 shutdown listen flock
        truncate ftruncate getcwd rename mkdir creat link symlink chmod fchmod gettimeofday getrlimit ugetrlimit
        setrlimit getrusage setreuid setregid setreuid32 setregid32 getgroups setgroups getgroups32 setgroups32
        setpgid capget capset rt_sigpending rt_sigsuspend sigaltstack utime utimes ustat statfs fstatfs
        getpriority sched_setparam sched_getparam sched_rr_get_interval mlock munlock pivot_root arch_prctl
        settimeofday umount2 swapon sethostname setdomainname delete_module removexattr lremovexattr fremovexattr
        tkill io_setup timer_gettime clock_settime clock_gettime clock_getres inotify_rm_watch set_robust_list
        timerfd_create timerfd_gettime eventfd2 pipe2 inotify_init1 setns memfd_create pkey_alloc clock_gettime64
        clock_settime64 clock_getres_time64 timer_gettime64 timerfd_gettime64 socketcall oldstat oldfstat
        oldlstat signal pidfd_open landlock_restrict_self clock_adjtime sched_rr_get_interval_time64
        clock_adjtime64 clone3 io_uring_setup ioprio_get fanotify_init fsopen process_mrelease""",
    3: """read write open poll lseek ioctl readv writev mprotect madvise msync mincore shmget shmat socket connect
        accept sendmsg recvmsg bind getsockname getpeername execve fcntl fcntl64 getdents getdents64 readlink
        chown fchown lchown chown32 fchown32 lchown32 setresuid getresuid setresgid getresgid setresuid32
        getresuid32 setresgid32 getresgid32 setpriority sched_setscheduler syslog mknod sysfs setitimer shmctl
        msgget semget semop msgctl init_module readahead listxattr llistxattr flistxattr tgkill sched_setaffinity
        sched_getaffinity io_cancel io_submit lookup_dcookie timer_create mq_notify mq_getsetattr ioprio_set
        inotify_add_watch mkdirat unlinkat futimesat symlinkat get_robust_list getcpu sched_setattr finit_module
        seccomp getrandom bpf mlock2 dup3 waitpid sigaction sigprocmask cacheflush close_range faccessat fchmodat
        quotactl_fd landlock_create_ruleset truncate64 ftruncate64 modify_ldt rt_sigqueueinfo pidfd_getfd bdflush
        ioperm signalfd membarrier set_mempolicy open_by_handle_at fsmount fspick open_tree statfs64 fstatfs64
        readdir sigsuspend lsm_list_modules""",
    4: """reboot rt_sigaction rt_sigprocmask pread64 pwrite64 sendfile sendfile64 socketpair ptrace wait4 semctl
        rt_sigtimedwait quotactl lgetxattr getxattr fgetxattr fadvise64 timer_settime clock_nanosleep kexec_load
        migrate_pages tee mknodat newfstatat fstatat64 renameat readlinkat openat openat2 accept4 signalfd4
        timerfd_settime fallocate epoll_ctl epoll_wait faccessat2 sched_getattr utimensat utimensat_time64
        timer_settime64 timerfd_settime64 clock_nanosleep_time64 rt_sigtimedwait_time64 rt_tgsigqueueinfo
        prlimit64 pkey_mprotect landlock_add_rule pidfd_send_signal semtimedop semtimedop_time64 msgsnd vmsplice
        request_key io_uring_register sync_file_range sendmmsg fchmodat2 cachestat futex_requeue futex_wake rseq
        mq_open fadvise64_64 listmount statmount lsm_get_self_attr lsm_set_self_attr set_mempolicy_home_node""",
    5: """mremap clone getsockopt setsockopt mount prctl msgrcv setxattr lsetxattr fsetxattr remap_file_pages
        linkat renameat2 fchownat mbind waitid mq_timedsend mq_timedreceive mq_timedsend_time64
        mq_timedreceive_time64 recvmmsg recvmmsg_time64 ppoll ppoll_time64 perf_event_open kcmp io_getevents
        select _newselect _llseek preadv pwritev execveat statx name_to_handle_at keyctl add_key process_madvise
        kexec_file_load mount_setattr get_mempolicy fanotify_mark fsconfig move_mount futex_waitv""",
    6: """sendto recvfrom futex futex_time64 pselect6 pselect6_time64 splice epoll_pwait epoll_pwait2 move_pages
        process_vm_readv process_vm_writev copy_file_range preadv2 pwritev2 mmap mmap2 ipc io_uring_enter
        io_pgetevents io_pgetevents_time64 futex_wait""",
}

X64 = "/usr/include/x86_64-linux-gnu/asm/unistd_64.h"
X86 = "/usr/include/x86_64-linux-gnu/asm/unistd_32.h"
ARM64 = "/usr/aarch64-linux-gnu/include/asm-generic/unistd.h"


def numbers(path):
    text = open(path).read()
    found = {}
    for name, n in re.findall(r"#define __NR(?:3264)?_(\w+)\s+(\d+)\s", text):
        found[int(n)] = name
    # Names that only depend on the size of an address.
    renamed = dict(re.findall(r"#define __NR_(\w+) __NR3264_(\w+)", text))
    sixty_four = {"fcntl", "statfs", "fstatfs", "truncate", "ftruncate", "lseek", "sendfile", "fstat", "mmap",
        "fadvise64"}
    fixed = {"fstatat": "newfstatat"}
    for n, name in found.items():
        if path == ARM64 and name not in renamed:
            found[n] = name if name in sixty_four else fixed.get(name, name)
    return {n: name for n, name in found.items() if name not in ("syscalls", "arch_specific_syscall")}


def main():
    counts = {name: n for n, names in COUNTS.items() for name in names.split()}
    print("# Made by tools/syscalls.py. Each line: number, name, how many values it receives.")
    for title, path in (("x64", X64), ("x86", X86), ("arm64", ARM64)):
        print(f"[{title}]")
        for n, name in sorted(numbers(path).items()):
            count = counts.get(name)
            if path == X86 and name in ("mmap", "select"):
                # The old ones receive the address of their values.
                count = 1
            if path == X86 and name in ("pread64", "pwrite64"):
                # The position takes two registers.
                count = 5
            print(n, name, "" if count is None else count)


main()
