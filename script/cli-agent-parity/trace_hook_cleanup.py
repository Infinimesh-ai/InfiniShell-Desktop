"""在原始探针等待窗口内记录私有 Job 后代与目录句柄的交集。"""
import _winapi
import ctypes as c
from ctypes import wintypes as w
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
from unittest.mock import patch

import probe_codex_hook_trust as probe
from probe_codex_plugin_cache_refresh import WindowsProbeJob, suspended_creation

kernel = c.WinDLL("kernel32", use_last_error=True)
nt = c.WinDLL("ntdll")
kernel.OpenProcess.restype = w.HANDLE
kernel.QueryFullProcessImageNameW.argtypes = [w.HANDLE, w.DWORD, w.LPWSTR, c.POINTER(w.DWORD)]
kernel.CloseHandle.argtypes = [w.HANDLE]
nt.NtQueryInformationFile.argtypes = [w.HANDLE, c.c_void_p, c.c_void_p, w.DWORD, w.DWORD]
nt.NtQueryInformationFile.restype = w.LONG
kernel.CreateFileW.argtypes = [w.LPCWSTR, w.DWORD, w.DWORD, c.c_void_p, w.DWORD, w.DWORD, w.HANDLE]
kernel.CreateFileW.restype = w.HANDLE

class JobIds(c.Structure):
    _fields_ = [('assigned', w.DWORD), ('count', w.DWORD), ('ids', c.c_size_t * 256)]

class FileIds(c.Structure):
    _fields_ = [('count', w.DWORD), ('ids', c.c_size_t * 256)]

def image(pid):
    h = kernel.OpenProcess(0x1000, False, pid)
    if not h:
        return 'exited'
    try:
        path = c.create_unicode_buffer(32768)
        size = w.DWORD(len(path))
        if kernel.QueryFullProcessImageNameW(h, 0, path, c.byref(size)):
            return Path(path.value).name
        return 'unknown'
    finally:
        kernel.CloseHandle(h)

def handles(path):
    result = {}
    for access in (0x10000, 0x80):
        h = kernel.CreateFileW(str(path), access, 7, None, 3, 0x02000000, None)
        if h == w.HANDLE(-1).value:
            result['delete_error' if access == 0x10000 else 'read_error'] = c.get_last_error()
            continue
        try:
            if access == 0x80:
                iosb, ids = (c.c_size_t * 2)(), FileIds()
                status = nt.NtQueryInformationFile(h, c.byref(iosb), c.byref(ids), c.sizeof(ids), 47)
                if status == 0:
                    result['holders'] = sorted(set(ids.ids[:ids.count]) - {os.getpid()})
                else:
                    result['query_status'] = status
        finally:
            kernel.CloseHandle(h)
    return result

jobs = []
started = time.monotonic()
def snapshot(event, root):
    descendants = {}
    for name, job, trace in jobs:
        ids = JobIds()
        job.check(job.kernel.QueryInformationJobObject(job.handle, 3, c.byref(ids), c.sizeof(ids), None))
        descendants[name] = [trace['pid'], {pid: image(pid) for pid in ids.ids[:ids.count]}]
    print('HOOK-TRACE', json.dumps(dict(event=event, seconds=round(time.monotonic()-started, 3),
          version=sys.argv[sys.argv.index('--codex-version')+1], jobs=descendants,
          root=handles(root), codex=handles(root/'codex'))), flush=True)

class Observed(subprocess.Popen):
    def __init__(self, args, **kwargs):
        cwd = kwargs.get("cwd")
        if not cwd or args[1] == 'app-server' or not Path(cwd).name.startswith('infinishell-hook-trust-'):
            super().__init__(args, **kwargs)
            return
        name = args[2] if args[1] == 'plugin' else args[1]
        job, trace = WindowsProbeJob(), {}
        jobs.append((name, job, trace))
        with suspended_creation(_winapi, job, args, kwargs['env'], cwd, trace):
            super().__init__(args, **kwargs)

class ObservedDirectory(tempfile.TemporaryDirectory):
    count = 0
    pending = None
    def cleanup(self):
        if not Path(self.name).name.startswith("infinishell-hook-trust-"):
            return super().cleanup()
        self.count += 1
        ObservedDirectory.pending = self
        if self.count in (1, 2, 6, 21, 45):
            snapshot(f'cleanup-{self.count}', Path(self.name))
        try:
            super().cleanup()
            ObservedDirectory.pending = None
        except PermissionError as error:
            if self.count in (1, 2, 6, 21, 45):
                print('HOOK-LOCK', error.winerror, Path(error.filename).relative_to(self.name).as_posix(), flush=True)
            raise

try:
    with patch.object(subprocess, 'Popen', Observed), patch.object(tempfile, 'TemporaryDirectory', ObservedDirectory):
        probe.main()
        report = json.loads(Path(sys.argv[sys.argv.index('--output') + 1]).read_bytes())
        receipt, = report['process_closes']
        print("HOOK-CLOSED", json.dumps({k: receipt[k] for k in [
            'job_assigned_before_resume', 'job_close_confirmed', 'root_exited_naturally', 'root_exit_code',
            'output_readers_eof', 'job_active_after_grace', 'job_active_after_cleanup', 'descendants_forced']}), flush=True)
finally:
    for name, job, trace in jobs:
        try:
            if job.active():
                job.terminate()
                if job.wait_empty(5):
                    raise RuntimeError('探针私有 Job 未清空')
        finally:
            job.close()
    if ObservedDirectory.pending is not None:
        snapshot_root = Path(ObservedDirectory.pending.name)
        print('HOOK-AFTER-JOBS', handles(snapshot_root), handles(snapshot_root/'codex'), flush=True)
        super(ObservedDirectory, ObservedDirectory.pending).cleanup()
