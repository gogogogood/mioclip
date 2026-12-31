import io, os, shutil, tarfile, urllib.request, json

VENDOR = os.path.abspath(os.path.join('vendor', 'nsh-platform-windows'))
if os.path.exists(VENDOR):
    shutil.rmtree(VENDOR)

url = 'https://static.crates.io/crates/nsh-platform-windows/0.11.1/download'
req = urllib.request.Request(url, headers={'User-Agent': 'MioClip-Personal-Build/1.0 (https://github.com/gogogogood/mioclip)'})
raw = urllib.request.urlopen(req, timeout=120).read()
print(f'Downloaded nsh-platform-windows 0.11.1 crate ({len(raw)} bytes)')

with tarfile.open(fileobj=io.BytesIO(raw), mode='r:gz') as tf:
    for member in tf.getmembers():
        prefix = 'nsh-platform-windows-0.11.1/'
        if not member.name.startswith(prefix):
            continue
        rel = member.name[len(prefix):]
        if not rel or rel in ('Cargo.lock', '.cargo-ok', '.cargo_vcs_info.json'):
            continue
        dest = os.path.join(VENDOR, rel)
        if member.isdir():
            os.makedirs(dest, exist_ok=True)
        elif member.isfile():
            os.makedirs(os.path.dirname(dest), exist_ok=True)
            f = tf.extractfile(member)
            with open(dest, 'wb') as out:
                out.write(f.read())

gfx_path = os.path.join(VENDOR, 'src', 'gfx.rs')
gfx = open(gfx_path, encoding='utf-8').read()
old = '''        let d3d = create_d3d(D3D_DRIVER_TYPE_HARDWARE).or_else(|err| {
            log::warn!("no hardware Direct3D device ({err}); drawing with WARP");
            create_d3d(D3D_DRIVER_TYPE_WARP)
        })?;'''
new = '''        // Custom personal build: force WARP (CPU software rasterizer), 0 dedicated VRAM.
        let d3d = create_d3d(D3D_DRIVER_TYPE_WARP)?;'''
assert gfx.count(old) == 1, 'gfx.rs WARP anchor not found or ambiguous'
open(gfx_path, 'w', encoding='utf-8', newline='\n').write(gfx.replace(old, new, 1))
print('Patched gfx.rs to force D3D_DRIVER_TYPE_WARP')

with open('Cargo.toml', 'a', encoding='utf-8', newline='\n') as f:
    f.write('\n[patch.crates-io]\nnsh-platform-windows = { path = "vendor/nsh-platform-windows" }\n')
print('Appended [patch.crates-io] to Cargo.toml')

cfg = json.load(open('nsh.json', encoding='utf-8'))
cfg['updater']['url'] = 'https://github.com/gogogogood/mioclip/releases/latest/download/latest.json'
json.dump(cfg, open('nsh.json', 'w', encoding='utf-8'), ensure_ascii=False, indent=2)
print('Redirected updater url away from official releases to avoid overwriting custom build')
