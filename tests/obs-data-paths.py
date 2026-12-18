"""Run in a fresh 64-bit process, without loading the UI or any OBS plugins."""
import argparse
import ctypes as c
import os
from pathlib import Path
from tempfile import TemporaryDirectory


def check(condition, message):
    if not condition:
        raise RuntimeError(message)


def verify(obs, cycles):
    obs.obs_get_version_string.restype = c.c_char_p
    obs.bnum_allocs.restype = c.c_long
    obs.obs_add_data_path.argtypes = [c.c_char_p]
    obs.obs_add_data_path.restype = None
    obs.obs_remove_data_path.argtypes = [c.c_char_p]
    obs.obs_remove_data_path.restype = c.c_bool
    obs.obs_find_data_file.argtypes = [c.c_char_p]
    obs.obs_find_data_file.restype = c.c_void_p
    obs.bfree.argtypes = [c.c_void_p]
    obs.bfree.restype = None

    def expect_empty():
        count = obs.bnum_allocs()
        check(count == 0, f"libobs has {count} outstanding allocation(s)")

    def check_lookup(marker):
        found = obs.obs_find_data_file(marker.name.encode())
        check(found, "Remaining path lost")
        try:
            check(marker.samefile(c.string_at(found).decode()), "Wrong data file")
        finally:
            obs.bfree(found)

    check(obs.obs_get_version_string() == b"32.1.0", "Expected OBS 32.1.0")
    expect_empty()
    with TemporaryDirectory() as tmp:
        base = Path(tmp)
        marker = base / "hook-data-path-probe.txt"
        marker.touch()
        path = (base.as_posix() + "/").encode()
        missing = path + b"unused/"
        for _ in range(1000):
            obs.obs_add_data_path(path)
            check(obs.bnum_allocs() > 0, "OBS allocation tracking inactive")
            check(obs.obs_remove_data_path(path), "Cannot remove path")
            expect_empty()

        obs.obs_add_data_path(missing)
        obs.obs_add_data_path(path)
        obs.obs_add_data_path(path)
        check(obs.obs_remove_data_path(missing), "Cannot remove first path")
        check(not obs.obs_remove_data_path(missing), "Removed nonexistent path")
        check(obs.obs_remove_data_path(path), "Cannot remove duplicate")
        check_lookup(marker)
        check(obs.obs_remove_data_path(path), "Cannot remove last path")
        check(not obs.obs_remove_data_path(path), "Unexpected duplicate")
        expect_empty()
        if cycles:
            # OBS allows caller-owned paths to persist across context shutdown.
            obs.obs_startup.argtypes = [c.c_char_p, c.c_char_p, c.c_void_p]
            obs.obs_startup.restype = c.c_bool
            obs.obs_shutdown.argtypes = []
            obs.obs_shutdown.restype = None
            for index in range(30):
                obs.obs_add_data_path(path)
                check(obs.obs_startup(b"en-US", None, None), "OBS startup failed")
                try:
                    check_lookup(marker)
                    if index % 2 == 0:
                        check(obs.obs_remove_data_path(path), "Removal before shutdown failed")
                finally:
                    obs.obs_shutdown()
                if index % 2:
                    check_lookup(marker)
                    check(obs.obs_remove_data_path(path), "Removal after shutdown failed")
                expect_empty()
            print("OBS startup/shutdown OK (30 cycles, 0 outstanding allocations)")
    print("OBS data paths OK (1000 cycles, multiple paths, 0 outstanding allocations)")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("runtime", type=Path)
    parser.add_argument("--cycles", action="store_true", help="also restart the OBS context 30 times")
    args = parser.parse_args()
    root = args.runtime.resolve(strict=True)
    with os.add_dll_directory(str(root)):
        verify(c.CDLL(str(root / "obs.dll")), args.cycles)
