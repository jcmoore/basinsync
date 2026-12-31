"""A model of events with rows by name and changes of schema apart from them, as FlexBuffers would have them.
usage: schema3.py [bug]   bugs: defaults, no-absent, strip-unknown, reuse-id, reuse-name, old-names"""
import hashlib, json, random, sys
BUG = sys.argv[1] if len(sys.argv) > 1 else None
MOD = 1 << 384
ABSENT = {'symbol': 'absent'}          # FlexBuffers' extension for Symbol.for("absent")
# A state: defs {id: {name, last, key: [field ids], fields: {id: {name, default, dropped}}}}, which are never deleted,
# and rows {(collection id, key values): {field id: value}}, without fields that have their initial default.
def tup(v):                            # stands for the tuple encoding: one form for each value
    if isinstance(v, dict): return ('d',) + tuple((k, tup(v[k])) for k in sorted(v))
    return ('l',) + tuple(map(tup, v)) if isinstance(v, (list, tuple)) else (type(v).__name__, v)
def one(*v): return int.from_bytes(hashlib.sha384(repr(tup(v)).encode()).digest(), 'big')
def digest(s): return (sum(one('def', c, d) for c, d in s[0].items()) + sum(one(c, k, r) for (c, k), r in s[1].items())) % MOD
def names(defs): return {d['name']: c for c, d in defs.items()}
def encode(s, n):                      # an event: only names, and ids only where a schema gives them
    ids = s[0] if BUG == 'old-names' else n[0]
    schema = [[s[0].get(c) and {'id': c, **s[0][c]}, n[0].get(c) and {'id': c, **n[0][c]}] for c in {**s[0], **n[0]} if s[0].get(c) != n[0].get(c)]
    edits = {}
    for at in set(s[1]) | set(n[1]):
        o, a = s[1].get(at), n[1].get(at)
        if o == a: continue
        c, k = at; d = ids.get(c) or n[0][c]; f = d['fields']
        name = lambda i: (f.get(i) or n[0][c]['fields'][i])['name']
        whole = lambda r: {**{name(i): v for i, v in zip(d['key'], k)}, **{name(i): v for i, v in r.items()}}
        if BUG != 'reuse-name': assert len({x['name'] for x in f.values()}) == len(f)
        if o is None: row = [None, whole(a)]
        elif a is None: row = [whole(o), None]
        else:
            was = {name(i): o.get(i, ABSENT) for i in set(o) | set(a) if o.get(i, ABSENT) != a.get(i, ABSENT)}
            if BUG == 'no-absent': was = {i: v for i, v in was.items() if v != ABSENT}
            row = [was, whole(a)]
        edits.setdefault(d['name'], {'key': [name(i) for i in d['key']], 'rows': []})['rows'].append(row)
    return json.dumps({'schema': schema, 'edits': edits})
def ints(d): return d and {**{k: v for k, v in d.items() if k != 'id'}, 'fields': {int(i): f for i, f in d['fields'].items()}}
def decode(b, defs):                   # against the schemas as they were, to (schema, rows) by id
    e = json.loads(b)
    schema = {(o or a)['id']: (ints(o), ints(a)) for o, a in e['schema']}
    after = {**defs, **{c: a for c, (_, a) in schema.items()}}; rows = {}
    for name, part in e['edits'].items():
        c = names(after)[name]; f = {x['name']: i for i, x in after[c]['fields'].items()}
        for o, a in part['rows']:
            k = tuple((a or o)[x] for x in part['key'])
            strip = lambda r: r and {f[x]: v for x, v in r.items() if x not in part['key'] and v != ABSENT}
            if o is not None and a is not None: o = {**a, **o}
            assert (c, k) not in rows, 'a key twice'
            rows[c, k] = (None if o is None else strip(o) or {}, None if a is None else strip(a) or {})
    return schema, rows
def apply(s, ch, back=False):
    out = []
    for had, changed in zip(s, ch):
        had = dict(had)
        for at, (o, a) in changed.items():
            if back: o, a = a, o
            assert had.get(at) == o, ('the old one differs', at, had.get(at), o)
            if a is None: had.pop(at, None)
            else: had[at] = a
        out.append(had)
    return tuple(out)
def compose(x, y):
    both = []
    for p, q in zip(x, y):
        out = dict(p)
        for at, (o, a) in q.items():
            first = out[at][0] if at in out else o
            if first == a: out.pop(at, None)
            else: out[at] = (first, a)
        both.append(out)
    return tuple(both)
def alter(s, c, **new): s[0][c] = {**s[0][c], **new}
def put(s, c, k, new):
    f = s[0][c]['fields']; row = {**({} if BUG == 'strip-unknown' else s[1].get((c, k), {})), **new}
    if BUG != 'defaults': row = {i: v for i, v in row.items() if v != f[i]['default']}
    s[1][c, k] = row
def view(s, c): return {k: {i: r.get(i, f['default']) for i, f in s[0][c]['fields'].items() if not f['dropped'] and i not in s[0][c]['key']} for (t, k), r in s[1].items() if t == c}
def run(seed):
    r = random.Random(seed); s = ({}, {}); states = [s]; events = []; count = [0]
    V = lambda: r.choice([None, 0, 1, -7, 'x', 'y' * 9, ''])
    POOL = ['a', 'b', 'c', 'd', 'e']   # few, so that names come back
    def fresh(taken):
        free = [x for x in POOL if x not in taken]; count[0] += 1
        return r.choice(free) if free else f'n{count[0]}'
    for _ in range(r.randrange(4, 30)):
        n = (dict(s[0]), dict(s[1])); added = set()
        for _ in range(r.randrange(1, 7)):
            what = r.random(); c = r.choice(list(n[0])) if n[0] else None
            if c is None or what < .04:
                new = max(n[0], default=0) + 1
                n[0][new] = {'name': fresh(names(n[0])), 'last': 1, 'key': [1], 'fields': {1: {'name': 'id', 'default': None, 'dropped': False}}}; continue
            d = n[0][c]; f = d['fields']; plain = [i for i in f if i not in d['key'] and not f[i]['dropped']]
            taken = {x['name'] for i, x in f.items() if BUG != 'reuse-name' or not x['dropped']}
            if what < .16:
                i = d['last'] + 1
                if BUG == 'reuse-id' and (gone := [i for i in f if f[i]['dropped']]): i = gone[0]
                alter(n, c, last=max(i, d['last']), fields={**f, i: {'name': fresh(taken), 'default': V(), 'dropped': False}}); added.add((c, i))
            elif what < .22 and plain: i = r.choice(plain); alter(n, c, fields={**f, i: {**f[i], 'dropped': True}})
            elif what < .28: i = r.choice(list(f)); alter(n, c, fields={**f, i: {**f[i], 'name': fresh(taken)}})
            elif what < .31: alter(n, c, name=fresh(names(n[0])))
            elif what < .34 and (gone := [i for i in f if f[i]['dropped']]) and BUG not in ('reuse-name', 'reuse-id'): i = r.choice(gone); alter(n, c, fields={**f, i: {**f[i], 'dropped': False}})
            elif what < .45: n[1].pop((c, (r.randrange(4),)), None)
            else: put(n, c, (r.randrange(4),), {i: V() for i in plain if r.random() < .6})
        e = encode(s, n); events.append(e); ch = decode(e, s[0])
        assert apply(s, ch) == n, 'replay'
        assert apply(n, ch, True) == s, 'undo'
        for c in s[0]:
            a, b = view(s, c), view(n, c)
            for k in a:
                if (c, k) not in ch[1]:
                    for i in b.get(k, {}):
                        assert b[k][i] == a[k].get(i, s[1][c, k].get(i, n[0][c]['fields'][i]['default']) if (c, i) not in added else n[0][c]['fields'][i]['default']), 'a row changed its meaning'
        s = n; states.append(s)
    for _ in range(5):
        i, j = sorted(r.sample(range(len(states)), 2)); net, at = ({}, {}), states[i]
        for e in events[i:j]: ch = decode(e, at[0]); net = compose(net, ch); at = apply(at, ch)
        assert apply(states[i], net) == states[j]
        assert decode(encode(states[i], states[j]), states[i][0]) == net, 'one net change, by the last names'
        assert digest(at) == digest(states[j])
    if s[0]:                           # an older writer, going back, and one form for each row
        c = next(iter(s[0])); x = (dict(s[0]), dict(s[1])); i = x[0][c]['last'] + 1
        x[1][c, (9,)] = {}; alter(x, c, last=i, fields={**x[0][c]['fields'], i: {'name': 'late', 'default': 'd', 'dropped': False}})
        y = (dict(x[0]), dict(x[1])); put(y, c, (9,), {i: 'd'}); assert digest(x) == digest(y), 'one form for each row'
        put(y, c, (9,), {i: 'new'}); others = [j for j, f in y[0][c]['fields'].items() if j not in (1, i)]
        f = y[0][c]['fields']; alter(y, c, fields={**f, i: {**f[i], 'dropped': True}})
        put(y, c, (9,), {j: 'between' for j in others[:1]}); alter(y, c, fields=f)
        assert view(y, c)[(9,)][i] == 'new', 'going back lost a value'
n = 1500
for seed in range(n): run(seed)
print('ok', n, 'streams')
