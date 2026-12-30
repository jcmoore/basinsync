# Lines of code that runs, and of specification and proof, by `line_count`-like rules: a function is
# code unless it is `spec` or `proof`; in code, `proof {}`, `assert`, `requires`/`ensures`/`invariant`/
# `decreases` and ghost lets are proof.
import re,sys
tot=[0,0,0]
for f in sys.argv[1:]:
    code=proof=spec=0
    mode=None; depth=0; block=None; clause=False; inexec=False
    for raw in open(f):
        l=raw.strip()
        if not l or l.startswith('//') or l.startswith('#[') : continue
        opens=l.count('{')-l.count('}')
        if mode is None:
            if re.match(r'(pub )?(open |closed |broadcast )*(spec|proof) fn|(pub )?ghost enum|pub type (Bytes|Pairs|Children|Shapes|Entry)\b',l) or re.match(r'(pub )?(open |closed )*spec fn',l):
                mode='spec' if 'spec fn' in l or 'type' in l or 'ghost' in l else 'proof'; depth=0; seen=False
        if mode:
            if mode=='spec': spec+=1
            else: proof+=1
            depth+=opens
            if '{' in l: seen=True
            if (seen and depth<=0) or l.endswith(';') and not seen: mode=None
            continue
        if block is not None:
            proof+=1; block+=opens
            if block<=0: block=None
            continue
        if clause:
            if l=='{' or re.match(r'^\{',l): clause=False; code+=1; continue
            proof+=1
            if l==';' or l.endswith(';'): clause=False
            continue
        if re.match(r'(requires|ensures|invariant|decreases|returns)\b',l):
            clause=True; proof+=1
            if l.endswith('{') : clause=False
            continue
        if re.match(r'proof \{',l) or re.match(r'assert\b.*\bby\b.*\{$|assert forall',l):
            proof+=1
            block=opens if opens>0 else None
            continue
        if re.match(r'(assert\b|let ghost\b|let mut ghost|let ghost mut)',l):
            proof+=1; continue
        code+=1
    print(f"{f}: code {code}, spec {spec}, proof {proof}"); tot[0]+=code; tot[1]+=spec; tot[2]+=proof
print("total: code %d, spec %d, proof %d"%tuple(tot))
