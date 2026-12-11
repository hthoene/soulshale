import json, re, sys
tags_dir, regs_path, rs_path = sys.argv[1:4]
regs = json.load(open(regs_path))
blocks = {k: v['protocol_id'] for k, v in regs['minecraft:block']['entries'].items()}
cache = {}
def resolve(name):
    if name in cache: return cache[name]
    ns, path = name.split(':')
    j = json.load(open(f"{tags_dir}/{path}.json"))
    out = set()
    for v in j['values']:
        req = True
        if isinstance(v, dict): req = v.get('required', True); v = v['id']
        if v.startswith('#'): out |= resolve(v[1:])
        elif v in blocks: out.add(blocks[v])
        elif req: raise SystemExit(f"unknown {v} in {name}")
    cache[name] = out
    return out
s = open(rs_path).read()
pat = re.compile(r'(Tag::new\(\s*\d+,\s*"([^"]+)",\s*&\[)([^\]]*)(\])', re.S)
changed = 0
def sub(m):
    global changed
    ids = sorted(resolve(m.group(2)))
    new = ", ".join(map(str, ids))
    old = ", ".join(x.strip() for x in m.group(3).split(",") if x.strip())
    if old != new: changed += 1; print("changed", m.group(2))
    return m.group(1) + new + m.group(4)
s = pat.sub(sub, s)
open(rs_path, 'w').write(s)
print("changed", changed)
