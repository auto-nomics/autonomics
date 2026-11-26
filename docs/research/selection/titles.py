"""List title-flag papers for selected columns. Usage: python titles.py corpus.json col [col ...]"""
import json, sys
import occupancy_vasc as o

recs = json.loads(open(sys.argv[1]).read())["records"]
want = sys.argv[2:]
for col in want:
    j = [k for k, (n, _) in enumerate(o.COL_RE) if n == col][0]
    rx = o.COL_RE[j][1]
    print(f"\n=== {col}")
    for x in sorted(recs, key=lambda x: x["year"]):
        if rx.search(x["title"]):
            print(f"  {x['year']} {x['title'][:105]}")
