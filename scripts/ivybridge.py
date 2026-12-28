"""Builds ggml-cpu-ivybridge.dll, the voice engine for processors with AVX and F16C but no AVX2
(2012, for example an i7-3630QM). ggml leaves it out for the Microsoft compiler, which has no F16C
switch; defining the two macros is enough. On such a laptop it is about 4 times faster than the
sandybridge version they would get. Usage: python scripts/ivybridge.py <work folder>; the DLL lands
in <work folder>/out, and build.rs takes it from there (HL_VOICE_EXTRA)."""
import hashlib, io, pathlib, re, shutil, subprocess, sys, tarfile, urllib.request

work = pathlib.Path(sys.argv[1]).resolve()
lock = (pathlib.Path(__file__).parent.parent / "src-tauri" / "Cargo.lock").read_text("utf-8")
version, checksum = re.search(
    r'name = "transcribe-cpp-sys"\r?\nversion = "([^"]+)"\r?\nsource = [^\n]*\nchecksum = "([0-9a-f]{64})"', lock
).groups()
url = f"https://static.crates.io/crates/transcribe-cpp-sys/transcribe-cpp-sys-{version}.crate"
crate = urllib.request.urlopen(url, timeout=120).read()
if hashlib.sha256(crate).hexdigest() != checksum:
    sys.exit("transcribe-cpp-sys: the checksum differs from Cargo.lock")
work.mkdir(parents=True, exist_ok=True)
tarfile.open(fileobj=io.BytesIO(crate)).extractall(work, filter="data")
source = work / f"transcribe-cpp-sys-{version}"

cmake = source / "ggml" / "src" / "CMakeLists.txt"
text = cmake.read_text("utf-8")
after = "        ggml_add_cpu_backend_variant(sandybridge        SSE42 AVX)\n"
if text.count(after) != 1:
    sys.exit("ggml's CMakeLists.txt changed: look at this script again")
added = """        ggml_add_cpu_backend_variant(ivybridge          SSE42 AVX)
        foreach(target ggml-cpu-ivybridge ggml-cpu-ivybridge-feats)
            target_compile_definitions(${target} PRIVATE GGML_F16C __F16C__)
        endforeach()
"""
cmake.write_text(text.replace(after, after + added), "utf-8")

# The switches transcribe-cpp-sys's build.rs uses for "dynamic-backends".
on = ["TRANSCRIBE_INSTALL", "TRANSCRIBE_BUILD_SHARED", "TRANSCRIBE_GGML_BACKEND_DL", "GGML_CPU_ALL_VARIANTS", "TRANSCRIBE_X86_CONSERVATIVE"]
off = ["GGML_NATIVE", "TRANSCRIBE_BUILD_TESTS", "TRANSCRIBE_BUILD_EXAMPLES", "TRANSCRIBE_BUILD_TOOLS", "TRANSCRIBE_USE_OPENMP", "TRANSCRIBE_USE_SYSTEM_BLAS"]
build = work / "b"
subprocess.run(["cmake", "-S", source, "-B", build, *[f"-D{n}=ON" for n in on], *[f"-D{n}=OFF" for n in off]], check=True)
subprocess.run(["cmake", "--build", build, "--config", "Release", "--target", "ggml-cpu-ivybridge", "-j", "4"], check=True)
out = work / "out"
out.mkdir(exist_ok=True)
found = list(build.rglob("ggml-cpu-ivybridge.dll"))
if not found:
    sys.exit("ggml-cpu-ivybridge.dll was not built")
shutil.copy(found[0], out)
print("built", out / found[0].name)
