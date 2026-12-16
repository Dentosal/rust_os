from typing import (
    List,
    Optional,
    Set,
    Union,
)

from pathlib import Path
from os import environ, path as os_path
from shutil import which

from natsort import natsorted
import toml

from ninja_syntax import Writer, PathArg, Rule, Build, Command


def dir_files(path: Union[Path, str], suffix=None, filter_start=False) -> Set[Path]:
    assert not suffix or suffix.startswith(".")
    path = Path(path)

    def suffix_ok(s):
        if suffix is None:
            return True
        elif isinstance(suffix, str):
            return s == suffix
        else:
            return s in suffix

    def start_ok(s):
        if not filter_start:
            return True
        return not (s.startswith("_") or s.startswith("."))

    return {
        p
        for p in path.iterdir()
        if p.is_file() and suffix_ok(p.suffix) and start_ok(p.stem)
    }


def sort_paths(paths) -> List[Path]:
    return natsorted(list(paths))  # type: ignore


def subdirs(path: Union[Path, str]) -> Set[Path]:
    return {p for p in Path(path).iterdir() if p.is_dir()}


OUTPUT_FILE = environ.get("NG_OUTPUT", "build.ninja")
KERNEL_FEATURES = environ.get("KERNEL_FEATURES", "")

ROOT_DIR = Path(".")

CREATE_DIRS = [
    ROOT_DIR / "build",
    ROOT_DIR / "build/boot",
    ROOT_DIR / "build/modules",
]

CCGEN_FILES = sort_paths(dir_files(ROOT_DIR / "build_config/constants/", ".toml", True))
CCGEN_OPTFILE = ROOT_DIR / "build_config/constants/_options.toml"

_boot_consts = {
    c["name"]: c["value"]
    for c in toml.load(ROOT_DIR / "build_config/constants/1_boot.toml")["constant"]
}
BOOTLOADER_SECTOR_COUNT = int(_boot_consts["BOOTLOADER_SECTOR_COUNT"], 0)
# Stage0 (MBR) and stage1 take one sector each, the rest is for stage2
STAGE2_MAX_SECTORS = BOOTLOADER_SECTOR_COUNT - 2
STAGE2_MAX_BYTES = STAGE2_MAX_SECTORS * 512
CCGEN_OUTDIR = ROOT_DIR / "build"

TARGET = "d7os"

KERNEL_TARGET = ROOT_DIR / "d7os.json"
USER_TARGET = ROOT_DIR / "libs/d7abi/d7abi.json"
HOST_TARGET = None  # Native, for build tools

# Native binaries used by the build itself
UTILITY_BINARIES = [
    (ROOT_DIR / "libs/d7initrd/", "mkimg"),
    (ROOT_DIR / "libs/elf2bin/", "elf2bin"),
]

# A disk of 0x5000 0x200-byte sectors, 10 * 2**20 bytes, ten mebibytes
DISK_SIZE_SECTORS = 0x5000
DISK_SIZE_BYTES = 0x200 * DISK_SIZE_SECTORS
IMAGE_MAX_SIZE_SECTORS = 0x500
IMAGE_MAX_SIZE_BYTES = 0x200 * DISK_SIZE_SECTORS

assert DISK_SIZE_BYTES % 0x10000 == 0


class files:
    # Config files
    KERNEL_LINKER_SCRIPT = ROOT_DIR / "build_config/linker.ld"

    # Output/intermediate artifacts
    BOOT0 = ROOT_DIR / "build/boot/stage0.bin"
    BOOT1 = ROOT_DIR / "build/boot/stage1.bin"
    BOOT2 = ROOT_DIR / "build/boot/stage2.bin"
    KERNEL_ORIGINAL = ROOT_DIR / "build/kernel_original.elf"
    KERNEL_STRIPPED = ROOT_DIR / "build/kernel_stripped.elf"
    DISK_IMG = ROOT_DIR / "build/disk.img"
    DATA_DISK_IMG = ROOT_DIR / "build/data_disk.img"


def cmd_nasm(format: str, output: Path, inputs: List[Path]) -> Command:
    return Rule(
        "nasm",
        description="Nasm",
        command=f"nasm -f {format} -o {output} " + " ".join(map(str, inputs)),
        outputs=[output],
    ).extend_to_command(inputs=inputs)


def cmd_stripped_copy(original: Path, stripped: Path) -> Command:
    if which("x86_64-elf-ld") is not None:
        strip = "x86_64-elf-strip"
    else:
        strip = "strip"

    return Rule(
        "strip",
        description=f"strip {original.stem} to {stripped}",
        command=[f"{strip} {original} -o {stripped}"],
        outputs=[stripped],
    ).extend_to_command(inputs=[original])


def cmd_linker(linker_script: Path, output: Path, inputs: List[Path]) -> Command:
    if which("x86_64-elf-ld") is not None:
        ld = "x86_64-elf-ld"
    else:
        ld = "ld"
    return Rule(
        "linker",
        description="Invoke linker",
        command=[
            f"{ld} -z max-page-size=0x1000 --gc-sections -T {linker_script} -o {output} "
            + " ".join(map(str, inputs)),
        ],
        outputs=[output],
    ).extend_to_command(inputs=inputs)


def cmd_cargo_bin(pdir: Path, binary: str) -> Command:
    with (pdir / "Cargo.toml").open("r") as f:
        cratename = toml.load(f)["package"]["name"]

    return Rule(
        "cargo_bin",
        outputs=[pdir / "target" / "release" / binary],
        description="Invoke cargo to build a native binary.",
        command=[
            f"cd {pdir.resolve(strict=True)}",
            f"cargo build --bin {binary} --release"
            + " --config 'future-incompat-report.frequency=\"never\"' --color=always",
            "cd -",
        ],
        depfile=pdir / f"target/release/{binary}.d",
    ).extend_to_command()


def cmd_cargo_cross_bin(
    pdir: Path, target_json: Path, features: Optional[str] = None
) -> Command:
    with (pdir / "Cargo.toml").open("r") as f:
        cratename = toml.load(f)["package"]["name"]

    return Rule(
        "cargo_cross_bin",
        description=f"Invoke cargo in cross-compiler mode for {pdir.stem or 'kernel'}",
        outputs=[pdir / "target" / target_json.stem / "release" / cratename],
        command=[
            f"cd {pdir.resolve(strict=True)}",
            f"cargo build --target {target_json.resolve(strict=True)} --release"
            + " --config 'future-incompat-report.frequency=\"never\"' --color=always"
            + " -Z build-std=core,alloc -Zjson-target-spec  -Z build-std-features=compiler-builtins-mem"
            + (f" --features {features}" if features else ""),
            "cd -",
        ],
        depfile=pdir / f"target/{target_json.stem}/release/{cratename}.d",
    ).extend_to_command()


def cmd_cargo_cross_lib(
    pdir: Path, target_json: Path, features: Optional[str] = None
) -> Command:
    with (pdir / "Cargo.toml").open("r") as f:
        cratename = toml.load(f)["package"]["name"]

    return Rule(
        "cargo_cross_lib",
        description=f"Invoke cargo in cross-compiler mode for {pdir.stem or 'kernel'}",
        outputs=[pdir / "target" / target_json.stem / "release" / f"lib{cratename}.a"],
        command=[
            f"cd {pdir.resolve(strict=True)}",
            f"cargo build --target {target_json.resolve(strict=True)} --release"
            + " --config 'future-incompat-report.frequency=\"never\"' --color=always"
            + " -Z build-std=core,alloc -Zjson-target-spec -Z build-std-features=compiler-builtins-mem"
            + (f" --features {features}" if features else ""),
            "cd -",
        ],
        depfile=pdir / f"target/{target_json.stem}/release/lib{cratename}.d",
    ).extend_to_command()


def cmd_cargo_clippy(
    pdir: Path,
    target_json: Optional[Path],
    features: Optional[str] = None,
    lib_only: bool = False,
) -> Command:
    """Clippy for the crate at `pdir`, for a target json, or for the host if `None`.
    Has no outputs, so it always runs, and cargo decides what to check.
    `lib_only` skips the crate's binaries, e.g. host tools in a no_std lib crate."""
    with (pdir / "Cargo.toml").open("r") as f:
        cratename = toml.load(f)["package"]["name"]

    target_name = target_json.stem if target_json else "host"
    target_args = (
        f" --target {target_json.resolve(strict=True)}"
        + " -Z build-std=core,alloc -Zjson-target-spec -Z build-std-features=compiler-builtins-mem"
        if target_json
        else ""
    )

    return Rule(
        "cargo_clippy",
        description=f"Clippy for {pdir.name or 'kernel'} ({target_name})",
        # Pseudo path, not created
        outputs=[Path(f"pseudo-clippy-{cratename}-{target_name}")],
        command=[
            f"cd {pdir.resolve(strict=True)}",
            f"cargo clippy --release{target_args}"
            + (" --lib" if lib_only else "")
            + " --config 'future-incompat-report.frequency=\"never\"' --color=always"
            + (f" --features {features}" if features else ""),
            "cd -",
        ],
        # Output straight to the terminal, one crate at a time
        pool="console",
    ).extend_to_command(inputs=[ROOT_DIR / "build/constants.rs"])


def crate_path_deps(pdir: Path) -> List[tuple]:
    """Path dependencies of the crate at `pdir`, as `(dir, is_host)` pairs.
    `is_host` is set for build-dependencies, which are compiled for the host."""
    manifest = toml.load(pdir / "Cargo.toml")
    sections = [(manifest.get("dependencies", {}), False)]
    sections.append((manifest.get("build-dependencies", {}), True))
    for target in manifest.get("target", {}).values():
        sections.append((target.get("dependencies", {}), False))
        sections.append((target.get("build-dependencies", {}), True))
    return [
        (Path(os_path.normpath(pdir / dep["path"])), is_host)
        for deps, is_host in sections
        for dep in deps.values()
        if isinstance(dep, dict) and "path" in dep
    ]


def crate_is_proc_macro(pdir: Path) -> bool:
    return bool(toml.load(pdir / "Cargo.toml").get("lib", {}).get("proc-macro", False))


# Read initrd file list
with open(ROOT_DIR / "build_config/initrd_files.txt") as f:
    initrd_files = {}
    for line in f:
        line = line.split("#", 1)[0].strip()
        if line:
            assert line.count("=") == 1, f"Invalid line {line !r}"
            l, r = line.split("=")
            initrd_files[l] = r

# Read data disk file list
with open(ROOT_DIR / "build_config/data_files.txt") as f:
    data_files = {}
    data_files_folders = []
    for line in f:
        line = line.split("#", 1)[0].strip()
        if line:
            assert line.count("=") == 1, f"Invalid line {line !r}"
            l, r = line.split("=")
            data_files[l] = r
            # Folders, recursively
            for i, c in enumerate(l):
                if c == "/":
                    data_files_folders.append(l[:i])
    data_files_folders = list(set(data_files_folders)) # dedup
    data_files_folders.sort(key=lambda p: p.split("/"))



(ROOT_DIR / "build").mkdir(exist_ok=True)
with open(OUTPUT_FILE, "w") as f:
    w = Writer(f)

    # Settings
    w.variable("ninja_required_version", "1.10")
    w.variable("builddir", "build/")

    # Build steps
    w.command(
        Rule(
            "setup_build_fs",
            description="Build filesystem structure",
            command=[f"mkdir -p {d}" for d in CREATE_DIRS],
            outputs=CREATE_DIRS,
        ).extend_to_command(inputs=[])
    )

    w.command(
        Rule(
            "create_disk",
            description="Create a disk image and write bootloader and kernel",
            command=[
                f"dd if=/dev/zero of={files.DISK_IMG} bs={0x10000}"
                + f" count={DISK_SIZE_BYTES // 0x10000} conv=notrunc",
                f"dd if={files.BOOT0} of={files.DISK_IMG} conv=notrunc bs=512 seek=0 count=1",
                f"dd if={files.BOOT1} of={files.DISK_IMG} conv=notrunc bs=512 seek=1 count=1",
                f"dd if={files.BOOT2} of={files.DISK_IMG} conv=notrunc bs=512 seek=2 count={STAGE2_MAX_SECTORS}",
                f"dd if={files.KERNEL_STRIPPED} of={files.DISK_IMG} conv=notrunc bs=512 seek={BOOTLOADER_SECTOR_COUNT}",
                " ".join(
                    [
                        str(ROOT_DIR / "libs/d7initrd/target/release/mkimg"),
                        str(files.DISK_IMG),
                        "$$(python3 -c 'import os; print(os.stat(\""
                        + str(files.KERNEL_STRIPPED)
                        + '").st_size // 0x200 + 8)'
                        "')",
                    ]
                    + [f"{l.strip()}={r.strip()}" for l, r in initrd_files.items()]
                ),
            ],
            outputs=[files.DISK_IMG],
        ).extend_to_command(
            inputs=[
                files.BOOT0,
                files.BOOT1,
                files.BOOT2,
                files.KERNEL_STRIPPED,
                ROOT_DIR / "build/process_common.bin",
                ROOT_DIR / "libs/d7initrd/target/release/mkimg",
            ]
            + [Path(v) for v in initrd_files.values()]
        )
    )

    w.command(
        Rule(
            "create_data_disk",
            description="Create a data disk image and copy files to it",
            command=[
                f"rm -f {files.DATA_DISK_IMG}",
                f"mkfs.fat -C -F 32 -n DATADISK {files.DATA_DISK_IMG} 1048576"
            ]
                + [f"mmd -i {files.DATA_DISK_IMG} ::/{f}" for f in data_files_folders]
                + [f"mcopy -i {files.DATA_DISK_IMG} -so {r.strip()} ::/{l.strip()}" for l, r in data_files.items()],
            outputs=[files.DATA_DISK_IMG],
        ).extend_to_command(
            inputs=[Path(v) for v in data_files.values()]
        )
    )

    w.command(
        Rule(
            "constcodegen",
            description="Run constcodegen",
            command=f"constcodegen --options {CCGEN_OPTFILE} -t {CCGEN_OUTDIR} "
            + " ".join(map(str, CCGEN_FILES)),
            outputs=[CCGEN_OUTDIR / "constants.rs", CCGEN_OUTDIR / "constants.asm"],
        ).extend_to_command(
            inputs=[CCGEN_OPTFILE] + CCGEN_FILES,
        )
    )

    w.command(
        cmd_nasm(
            format="bin",
            output=ROOT_DIR / "build/boot/stage0.bin",
            inputs=[ROOT_DIR / "src/boot/stage0.asm"],
        ).add_input(ROOT_DIR / "build/constants.asm")
    )

    w.command(
        cmd_nasm(
            format="bin",
            output=ROOT_DIR / "build/boot/stage1.bin",
            inputs=[ROOT_DIR / "src/boot/stage1.asm"],
        ).add_input(ROOT_DIR / "build/constants.asm")
    )

    w.command(
        cmd_nasm(
            format="elf64",
            output=ROOT_DIR / "build/boot/entry.elf",
            inputs=[ROOT_DIR / "libs/d7boot/src/entry.asm"],
        ).add_input(ROOT_DIR / "build/constants.asm")
    )

    w.command(
        cmd_cargo_cross_lib(
            pdir=ROOT_DIR / "libs/d7boot/",
            target_json=ROOT_DIR / "d7os.json",
        )
    )

    w.command(
        cmd_linker(
            linker_script=ROOT_DIR / "libs/d7boot/linker.ld",
            output=ROOT_DIR / "build/boot/stage2.elf",
            inputs=[
                ROOT_DIR / "build/boot/entry.elf",
                ROOT_DIR / "libs/d7boot/target/d7os/release/libd7boot.a",
            ],
        )
    )

    w.command(
        Rule(
            name="elf2bin_bootstage2",
            command=[
                " ".join(
                    map(
                        str,
                        [
                            ROOT_DIR / "libs/elf2bin/target/release/elf2bin",
                            ROOT_DIR / "build/boot/stage2.elf",
                            ROOT_DIR / "build/boot/stage2.bin",
                        ],
                    )
                ),
                # Fail if stage2 doesn't fit in the sectors stage0 loads,
                # as dd would silently truncate it when creating the disk image
                'python3 -c "import os,sys;'
                + f" p='{ROOT_DIR / 'build/boot/stage2.bin'}';"
                + " s=os.path.getsize(p);"
                + f" s<={STAGE2_MAX_BYTES} or (sys.exit("
                + f"f'stage2.bin is {{s}} bytes, max {STAGE2_MAX_BYTES} ({STAGE2_MAX_SECTORS} sectors)'))\"",
            ],
            outputs=[ROOT_DIR / "build/boot/stage2.bin"],
        ).extend_to_command(
            inputs=[
                ROOT_DIR / "build/boot/stage2.elf",
                ROOT_DIR / "libs/elf2bin/target/release/elf2bin",
            ]
        )
    )

    w.command(
        cmd_nasm(
            format="elf64",
            output=ROOT_DIR / "build/kernel_entry.o",
            inputs=[ROOT_DIR / "src/entry.asm"],
        )
        .add_input(ROOT_DIR / "build/constants.asm")
        .add_input(ROOT_DIR / "build/constants.rs")
    )

    w.command(
        cmd_nasm(
            format="bin",
            output=ROOT_DIR / "build/smp_ap_startup.bin",
            inputs=[ROOT_DIR / "src/asm_misc/smp_ap_startup.asm"],
        ).add_input(ROOT_DIR / "build/constants.asm")
    )

    w.command(
        cmd_nasm(
            format="bin",
            output=ROOT_DIR / "build/process_common.bin",
            inputs=[ROOT_DIR / "src/asm_misc/process_common.asm"],
        ).add_input(ROOT_DIR / "build/constants.asm")
    )

    # Kernel
    w.command(
        cmd_cargo_cross_bin(
            pdir=ROOT_DIR,
            target_json=ROOT_DIR / "d7os.json",
            features=KERNEL_FEATURES,
        )
        .add_input(ROOT_DIR / "build/constants.rs")
        .add_input(ROOT_DIR / "build/smp_ap_startup.bin")
        .add_input(ROOT_DIR / "build/kernel_entry.o")
    )

    w.command(
        cmd_stripped_copy(
            ROOT_DIR / "target/d7os/release/d7os",
            files.KERNEL_STRIPPED,
        )
    )

    # Utility binaries
    for (pdir, binary) in UTILITY_BINARIES:
        w.command(cmd_cargo_bin(pdir, binary))

    # Modules
    for path in subdirs(ROOT_DIR / "modules/"):
        with (path / "Cargo.toml").open("r") as f:
            cratename = toml.load(f)["package"]["name"]

        w.comment(f"Module {cratename} at {path}")

        w.command(
            cmd_cargo_cross_lib(
                pdir=path, target_json=ROOT_DIR / "libs/d7abi/d7abi.json"
            )
        )

        w.command(
            cmd_linker(
                linker_script=ROOT_DIR / "libs/d7abi/linker.ld",
                inputs=[path / f"target/d7abi/release/lib{cratename}.a"],
                output=ROOT_DIR / "build/modules/" / (path.name + "_original.elf"),
            )
        )

        w.command(
            cmd_stripped_copy(
                original=ROOT_DIR / "build/modules" / (path.name + "_original.elf"),
                stripped=ROOT_DIR / "build/modules" / (path.name + ".elf"),
            )
        )

    # Clippy, with `ninja clippy`. Not built by default.
    # Every crate is checked for each target it's built for: the crates built above
    # for theirs, and each of their path dependencies for the targets it's used with.
    # Proc-macros and build-dependencies are compiled for the host.
    clippy_roots = [
        (ROOT_DIR, KERNEL_TARGET),
        (ROOT_DIR / "libs/d7boot", KERNEL_TARGET),
        *[(pdir, HOST_TARGET) for pdir, _ in UTILITY_BINARIES],
        *[(pdir, USER_TARGET) for pdir in sort_paths(subdirs(ROOT_DIR / "modules/"))],
    ]
    # Crate dir -> target -> whether the whole crate is checked, not just its lib
    clippy_checks: dict = {}
    worklist = [(Path(os_path.normpath(p)), t, True) for p, t in clippy_roots]
    while worklist:
        pdir, target, root = worklist.pop()
        if crate_is_proc_macro(pdir):
            target = HOST_TARGET
        seen = target in clippy_checks.setdefault(pdir, {})
        clippy_checks[pdir][target] = clippy_checks[pdir].get(target, False) or root
        if not seen:
            for dep, is_host in crate_path_deps(pdir):
                worklist.append((dep, HOST_TARGET if is_host else target, False))

    def target_order(t):
        return [KERNEL_TARGET, USER_TARGET, HOST_TARGET].index(t)

    clippy_commands = []
    for pdir in sorted(clippy_checks, key=lambda p: (p != Path("."), str(p))):
        for target, whole in sorted(clippy_checks[pdir].items(), key=lambda i: target_order(i[0])):
            command = cmd_cargo_clippy(
                pdir,
                target,
                features=KERNEL_FEATURES if pdir == Path(".") else None,
                lib_only=not whole,
            )
            if pdir == Path("."):
                command.add_input(ROOT_DIR / "build/smp_ap_startup.bin")
            clippy_commands.append(command)

    for command in clippy_commands:
        w.command(command)
    w.build("phony", ["clippy"], [o for c in clippy_commands for o in c.outputs])
    w.newline()

    w.command(
        Rule(
            name="check_ok",
            description="Check that the resulting image is valid",
            command=[f"python3 build_config/validate_build.py {IMAGE_MAX_SIZE_BYTES}"],
            outputs=[Path("pseudo-imgsize")],  # Pseudo path, not created
        ).extend_to_command(inputs=[files.KERNEL_STRIPPED])
    )

    w.default(["pseudo-imgsize", "build/disk.img", "build/data_disk.img"])
