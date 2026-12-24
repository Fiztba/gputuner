"""THIRD-PARTY-NOTICES.txt: the notices of everything the installer passes on.

Run it from the repository's root after a dependency, the Rust toolchain or .NET changes:
    python -X utf8 assets/make_notices.py

Read from the machine: the crates' own license files (cargo's registry), the notices that come
with the Rust toolchain, and those in the .NET runtime package the window is published with. Kept
in assets/notices, because no package brings them: the MinGW-w64 runtime's, WPF's, and
Microsoft's .NET Library License. A test (gt-cli, `texts`) fails when a crate is missing."""
import html
import json
import pathlib
import re
import subprocess

ROOT = pathlib.Path(__file__).resolve().parent.parent
KEPT = ROOT / 'assets' / 'notices'
RULE = '=' * 78


def run(*command):
    return subprocess.run(command, capture_output=True, check=True, encoding='utf-8', cwd=ROOT).stdout


def text_of(path):
    text = pathlib.Path(path).read_text(encoding='utf-8-sig').replace('\r', '').replace('\f', '\n')
    return '\n'.join(line.rstrip() for line in text.split('\n')).strip('\n')


def same(text):
    return re.sub(r'\W+', ' ', text).strip().lower()


def section(title, body):
    return f'{RULE}\n{title}\n{RULE}\n\n{body.strip()}\n'


def grouped(texts):
    """(name, text) pairs as one body: each different text once, under the names that carry it."""
    groups = {}
    for name, text in texts:
        groups.setdefault(same(text), (text, []))[1].append(name)
    out = []
    for text, names in sorted(groups.values(), key=lambda group: sorted(group[1])[0]):
        out.append(f'--- {", ".join(sorted(set(names)))}\n\n{text}')
    return '\n\n\n'.join(out)


def crates():
    found = []
    packages = json.loads(run('cargo', 'metadata', '--offline', '--locked', '--format-version', '1'))['packages']
    for package in packages:
        if package['source'] is None:
            continue
        folder = pathlib.Path(package['manifest_path']).parent
        files = [f for f in folder.iterdir() if re.match(r'licen[cs]e.*(mit|unicode)', f.name, re.I)]
        if not any('mit' in f.name.lower() for f in files):
            raise SystemExit(f'{package["name"]}: no MIT license file; look at what it is under')
        found += [(package['name'], text_of(f)) for f in files]
    return grouped(found)


def rust():
    doc = pathlib.Path(run('rustc', '--print', 'sysroot').strip()) / 'share' / 'doc' / 'rust'
    page = (doc / 'COPYRIGHT-library.html').read_text(encoding='utf-8')
    own, others = page.split('<h2 id="out-of-tree-dependencies">', 1)
    plain = html.unescape(re.sub(r'<[^>]+>', '', own))
    holders = sorted({line.strip() for line in re.findall(r'Copyright:(.*)', plain)})
    if not holders:
        raise SystemExit('the Rust notices have another form now')
    found = []
    for block in re.split(r'<h3>', others)[1:]:
        name = re.search(r'([\w-]+?)-\d', html.unescape(block)).group(1)
        files = re.findall(r'<summary><code>(.*?)</code></summary>\s*<pre>(.*?)</pre>', block, re.S)
        files = [(file, html.unescape(text).strip('\n')) for file, text in files]
        mit = [text for file, text in files if 'mit' in file.lower()]
        found += [(name, text) for text in (mit or [text for _, text in files])]
    parts = [
        'Copyright:\n' + '\n'.join(f'  {holder}' for holder in holders),
        *(text_of(doc / 'licenses' / f'{name}.txt') for name in ('MIT', 'Apache-2.0', 'LLVM-exception', 'Unicode-3.0')),
        'The libraries that the standard library is built with, or that are tested with it:',
        grouped(found),
    ]
    return '\n\n\n'.join(parts)


def dotnet():
    project = 'app/GpuTuner.App/GpuTuner.App.csproj'
    version = run('dotnet', 'msbuild', project, '-getProperty:BundledNETCoreAppPackageVersion').strip()
    packages = pathlib.Path.home() / '.nuget' / 'packages'
    runtime = packages / 'microsoft.netcore.app.runtime.win-x64' / version
    window = packages / 'microsoft.windowsdesktop.app.runtime.win-x64' / version
    if same(text_of(runtime / 'LICENSE.TXT')) != same(text_of(window / 'LICENSE')):
        raise SystemExit('.NET and WPF have different licenses now')
    return text_of(runtime / 'LICENSE.TXT'), text_of(runtime / 'THIRD-PARTY-NOTICES.TXT')


def main():
    license_text, notices = dotnet()
    parts = [
        'GPUTuner is under the GNU General Public License, version 3 or later: see license.txt.\n'
        'It comes with the parts below, each under its own license.\n',
        section('Microsoft .NET, with WPF (in gputuner-window.exe and beside it)',
                'Under the MIT License, but for these files.\n\n'
                'Under the Microsoft .NET Library License, given below:\n'
                '  the .NET runtime inside gputuner-window.exe\n'
                '  presentationnative_cor3.dll\n'
                '  vcruntime140_cor3.dll\n'
                '  wpfgfx_cor3.dll\n\n'
                'Under the Windows SDK License, https://learn.microsoft.com/legal/windows-sdk/license:\n'
                '  d3dcompiler_47_cor3.dll\n\n\n' + license_text),
        section('Microsoft .NET Library License', text_of(KEPT / 'dotnet-library.txt')),
        section('Notices that come with .NET', notices),
        section('Notices that come with WPF', text_of(KEPT / 'wpf.txt')),
        section('Rust libraries', crates()),
        section('The Rust standard library', rust()),
        section('The MinGW-w64 and GCC runtimes',
                'Parts of the GCC runtime are linked in under the GNU General Public License, version 3, with the\n'
                'GCC Runtime Library Exception, version 3.1, which lets programs built with GCC be under any license.\n\n\n'
                + text_of(KEPT / 'mingw-w64-runtime.txt')),
    ]
    out = ROOT / 'THIRD-PARTY-NOTICES.txt'
    out.write_text('\n\n'.join(parts), encoding='utf-8', newline='\n')
    print(f'{out.name}: {out.stat().st_size} bytes')


main()
