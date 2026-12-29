# 偏光（段階 121）の答え合わせ。
# 使い方: python3 tools/polar_check.py 場面.blend.json 幅 高さ 角度,角度,…（999 = フィルターなし） 出力.npy
#   絵の側: blendrt 場面.blend --size 幅 高さ -s 1024 --denoise off --no-png --raw 絵.raw --pl 角度（フィルターなしは --polar）
#
# カメラから、フィルターを通る向きに揺れる電場を、3 次元のベクトル（複素数）のまま 1 本ずつ追う。
# レンダラーのミュラー行列や軸の決め方とは別の計算。相反性から、出て行くエネルギーの割合が、その画素の明るさになる
import json,sys,numpy as np
G=json.load(open(sys.argv[1])); W,H=int(sys.argv[2]),int(sys.argv[3]); angs=[float(a) for a in sys.argv[4].split(",")]
tris=[]
for gi,g in enumerate(G["geo"]):
    v=np.array(g["v"])
    for f in g["f"]:
        for i in range(1,len(f)-1): tris.append((v[f[0]],v[f[i]],v[f[i+1]],gi))
P0=np.array([t[0] for t in tris]);E1=np.array([t[1]-t[0] for t in tris]);E2=np.array([t[2]-t[0] for t in tris]);GI=[t[3] for t in tris]
N=np.cross(E1,E2);N/=np.linalg.norm(N,axis=1)[:,None]
cen={gi:np.mean(np.array(g["v"]),0) for gi,g in enumerate(G["geo"])}
def hit(o,d,skip):
    p=np.cross(d,E2);det=np.einsum("ij,ij->i",E1,p)
    with np.errstate(all="ignore"):
        s=o-P0;u=np.einsum("ij,ij->i",s,p)/det;q=np.cross(s,E1);v=q@d/det;t=np.einsum("ij,ij->i",E2,q)/det
        ok=(np.abs(det)>1e-12)&(u>=0)&(v>=0)&(u+v<=1)&(t>1e-9)
    if skip>=0: ok[skip]=False
    if not ok.any(): return -1,0
    t=np.where(ok,t,np.inf);i=int(np.argmin(t));return i,t[i]
BND=12
def trace(o,d,E,skip,depth,ch):
    # E: 電場（|E|² = 残っているエネルギー）
    if depth>BND: return 0.0
    i,t=hit(o,d,skip)
    if i<0: return float(np.vdot(E,E).real)
    g=G["geo"][GI[i]];p=o+d*t;n=N[i].copy();ci=-d@n
    if g["kind"]=="glass": inside=((p-cen[GI[i]])@n<0)==(ci>0)
    else: inside=False
    if ci<0:n=-n;ci=-ci
    n1,n2=1.0,g["n"][ch]+1j*g["k"][ch] if g["kind"]=="metal" else complex(g["n"])
    if inside:n1,n2=float(np.real(n2)),1.0
    ct=np.sqrt(1-(n1/n2)**2*(1-ci*ci)+0j)
    if (n2*ct).imag<0: ct=-ct
    s=np.cross(d,n);l=np.linalg.norm(s)
    s=s/l if l>1e-9 else np.cross(d,[1,0,0] if abs(d[0])<.9 else [0,1,0]);s=s/np.linalg.norm(s)
    pi=np.cross(d,s);dr=d+2*ci*n;pr=np.cross(dr,s)
    Es,Ep=E@s,E@pi
    rs=(n1*ci-n2*ct)/(n1*ci+n2*ct);rp=(n2*ci-n1*ct)/(n2*ci+n1*ct)
    r=trace(p,dr,rs*Es*s+rp*Ep*pr,i,depth+1,ch)
    if g["kind"]=="glass" and abs(ct.imag)<1e-12:
        ct=ct.real;k=np.sqrt(n2*ct/(n1*ci)).real
        ts=2*n1*ci/(n1*ci+n2*ct);tp=2*n1*ci/(n2*ci+n1*ct)
        dt=(n1/n2)*d+((n1/n2)*ci-ct)*n;dt=dt/np.linalg.norm(dt);pt=np.cross(dt,s)
        r+=trace(p,dt,k*(ts*Es*s+tp*Ep*pt),i,depth+1,ch)
    return r
fr=np.array(G["frame"]);tr,br,bl,tl=fr;cam=np.array(G["cam"]);R=np.array(G["right"]);U=np.array(G["up"])
def row(y):
    out=np.zeros((len(angs),W,3))
    for x in range(W):
        q=tl+(tr-tl)*(x+.5)/W+(bl-tl)*(y+.5)/H;d=q-cam;d/=np.linalg.norm(d)
        for a,an in enumerate(angs):
            for ch in range(3):
                if an>900:   # フィルターなし: 2 つの向きの平均
                    e1=np.cross(d,U);e1/=np.linalg.norm(e1);e2=np.cross(d,e1)
                    out[a,x,ch]=.5*(trace(cam,d,e1+0j,-1,0,ch)+trace(cam,d,e2+0j,-1,0,ch))
                else:
                    th=np.radians(an);A=R*np.cos(th)-U*np.sin(th);e=np.cross(A,d);e/=np.linalg.norm(e)
                    out[a,x,ch]=trace(cam,d,e+0j,-1,0,ch)
    return out
if __name__=="__main__":
    import multiprocessing as mp
    with mp.Pool(10) as p: r=np.array(p.map(row,range(H)))
    np.save(sys.argv[5],r.transpose(1,0,2,3))
