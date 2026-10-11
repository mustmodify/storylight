import sys, statistics, math, os
sys.path.insert(0,'tools/lr-calibration')
import auto_set as a
SP=os.environ['SP']
pairs=[l.rstrip('\n').split('\t') for l in open(SP+"/aset/auto_wb_pairs.tsv",encoding='utf-8')]
t=open(SP+"/wb1.txt",encoding='utf-16',errors='replace').read()
res={l.split('\t')[0]:l.split('\t') for l in t.splitlines() if l.count('\t')>=12 and not l.startswith('photo')}
rows=[]
for f in pairs:
    name=f[2].split('/')[-1]
    x=a.packet(f[1])
    sk,st=float(a.tag(x,'Temperature')),float(a.tag(x,'Tint'))
    ak,at=f[12].split('/'); ak=float(ak); at=float(at)
    r=res[name]
    rows.append((name,sk,st,ak,at,float(r[4]),float(r[5]),float(r[6]),float(r[7])))
def corr(x,y):
    mx,my=statistics.mean(x),statistics.mean(y)
    sx=math.sqrt(sum((a-mx)**2 for a in x)); sy=math.sqrt(sum((b-my)**2 for b in y))
    return sum((a-mx)*(b-my) for a,b in zip(x,y))/(sx*sy)
lrb=[r[6] for r in rows]; ourb=[r[8] for r in rows]; lra=[r[5] for r in rows]; oura=[r[7] for r in rows]
print('n',len(rows))
print('corr LR move vs ours: da %.2f db %.2f'%(corr(lra,oura),corr(lrb,ourb)))
print('sign agree db: %d of %d'%(sum(1 for a,b in zip(lrb,ourb) if a*b>0),len(rows)))
dk=[r[3]-r[1] for r in rows]
print('LR Kelvin move (auto - as shot): median %.0f, range %.0f..%.0f; abs median %.0f'%(statistics.median(dk),min(dk),max(dk),statistics.median(abs(d) for d in dk)))
print('corr(Auto kelvin, as-shot kelvin) %.2f'%corr([r[3] for r in rows],[r[1] for r in rows]))
print('LR tint: as-shot median %.0f -> auto median %.0f'%(statistics.median(r[2] for r in rows),statistics.median(r[4] for r in rows)))
print('mean abs LR db %.1f, mean abs ours %.1f'%(statistics.mean(abs(v) for v in lrb),statistics.mean(abs(v) for v in ourb)))
s=sorted(rows,key=lambda r:r[3]-r[1])
for r in s[:5]+s[-5:]: print(r[0][:28].ljust(28),'asshot',int(r[1]),int(r[2]),'auto',int(r[3]),int(r[4]),'dK',int(r[3]-r[1]))
