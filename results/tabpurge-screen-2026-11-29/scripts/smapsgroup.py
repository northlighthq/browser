import sys, re, collections
def group(pid):
    g = collections.Counter(); name = None
    for line in open(f"/proc/{pid}/smaps"):
        if re.match(r"^[0-9a-f]+-[0-9a-f]+ ", line):
            parts = line.split(None, 5)
            name = parts[5].strip() if len(parts) > 5 else "<anon>"
            if name.startswith("/"): name = "file"
            if name.startswith("[anon:v8"): name = "[anon:v8*]"
            if name.startswith("/memfd") or "memfd" in name: name = "memfd"
        elif line.startswith(("Pss:", "SwapPss:")) and name != "file":
            g[name] += int(line.split()[1])
    return g
for pid in sys.argv[1:]:
    g = group(pid)
    tot = sum(g.values())
    print(pid, f"total {tot/1024:.0f} MiB", ", ".join(f"{k} {v/1024:.1f}" for k, v in g.most_common(8)))
