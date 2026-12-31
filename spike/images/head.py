"""usage: python3 -I head.py OUT-DIR COPIES   what head.sh measured, medians of 3"""
import glob, json, statistics, sys
rows = {}; sizes = {}
for path in sorted(glob.glob(f'{sys.argv[1]}/head-{sys.argv[2]}-*.jsonl')):
    page = int(path.split('-')[-3])
    for line in open(path):
        r = json.loads(line)
        if 'first_ms' in r: rows.setdefault((r['link_ms'], page, r['tail'], r['over'], r['since']), []).append(r)
        else: sizes[page, r['since']] = r
m = lambda all, k, n=None: statistics.median(r[k] if n is None else r[k][n] for r in all)
print('link page tail laid-over since | first 100 all-applied full | requests/MB first, all | changes KB, rows')
for k, all in sorted(rows.items()):
    print(*k, '|', *(round(m(all, x)) for x in ('first_ms', 'hundred_ms', 'applied_ms', 'full_ms')), '|', m(all, 'first_asked', 0), round(m(all, 'first_asked', 1) / 1e6, 2), m(all, 'asked', 0), round(m(all, 'asked', 1) / 1e6, 1), '|', round(all[0]['changes'] / 1e3), all[0]['rows_changed'])
for k, r in sorted(sizes.items()): print(k, {x: r[x] for x in ('image', 'backups', 'mean_pages', 'mean_again', 'mean_tree', 'medians')})
