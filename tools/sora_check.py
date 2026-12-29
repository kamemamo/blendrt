"""青空の偏り（段階 123）の答え合わせ。場面を作り、描き、独立な数値積分と比べる（1〜2 分）。

使い方: python3 tools/sora_check.py 作業フォルダ [blendrt の場所（既定 target/release/blendrt）]
フィルターを 0°・45°・90°・135° にして描いた空から、向きごとの偏りを 3×3 の行列（電場の積の平均）として求め、それだけを使って、
空気の分子で散った光（双極子の式）と、粗い金属の映り込み（GGX とフレネルの式を電場のまま計算）を数値積分する。
レンダラーのミュラー行列・軸の決め方・偏りの表は使わない。
"""
import math
import os
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor

import numpy as np
from scipy.spatial import cKDTree

R = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
W = os.path.abspath(sys.argv[1]) + '/'
B = sys.argv[2] if len(sys.argv) > 2 else R + '/target/release/blendrt'
os.makedirs(W, exist_ok=True)
subprocess.run(['/Applications/Blender.app/Contents/MacOS/Blender', '-b', '--factory-startup', '-P', R + '/scenes/make_sora_check_scene.py', '--', W[:-1]], check=True, capture_output=True)
def view(f,up):
    f=np.array(f,float); up=np.array(up,float); r=np.cross(f,up); r/=np.linalg.norm(r); u=np.cross(r,f)
    M=np.eye(4); M[:3,0]=r; M[:3,1]=u; M[:3,2]=-f; M[:3,3]=(0,0,2)
    n,fa=.01,1e5; P=np.zeros((4,4)); P[0,0]=P[1,1]=1; P[2,2]=-(fa+n)/(fa-n); P[2,3]=-2*fa*n/(fa-n); P[3,2]=-1
    return ','.join('%.9g'%x for x in list(M.ravel())+list(P.ravel())+[n])
F=[((1,0,0),(0,0,1)),((0,1,0),(0,0,1)),((-1,0,0),(0,0,1)),((0,-1,0),(0,0,1)),((0,0,1),(0,1,0))]
J=[]
for n in 's_multi s_preet s_twi s_moon'.split():
    for i,(f,u) in enumerate(F):
        for p in(0,45,90,135): J.append((f'{n}_f{i}_{p}',n,['--view',view(f,u)],p,'16'))
for n,s in(('a_sun','4096'),('a_pt','4096'),('a_sky','8192'),('r_4','2048'),('r_15','2048')):
    for p in(0,45,90,135,'off'): J.append((f'{n}_{p}',n,[],p,s))
def one(j):
    o,n,e,p,s=j
    r=subprocess.run([B,W+n+'.blend',*e,*(['--polar'] if p=='off' else ['--pl',str(p)]),'--rgb','--size','48','48','-s',s,'--denoise','off','--no-png','--raw',W+o+'.raw'],capture_output=True,text=True)
    return o+r.stderr[-200:] if r.returncode or '警告' in r.stderr else None
with ThreadPoolExecutor(4) as x: r=[a for a in x.map(one,J) if a]
print(len(J),'失敗',len(r),r[:3])
N=48; P=[0,45,90,135]
rd=lambda n:np.fromfile(W+n+'.raw',np.float32).reshape(N,N,4)[...,:3].astype(float)
nm=lambda v:v/np.linalg.norm(v,axis=-1,keepdims=True)
def rays(f,up,h=1.0):
    f=np.array(f,float); r=nm(np.cross(f,np.array(up,float))); u=np.cross(r,f); x=(np.arange(N)+.5)/N*2-1
    d=f+h*x[None,:,None]*r-h*x[:,None,None]*u; w=(2*h/N)**2/np.linalg.norm(d,axis=2)**3; return nm(d),r,u,w
def tax(d,r,u,p):
    p=math.radians(p); return nm(np.cross(r*math.cos(p)-u*math.sin(p),d))
def tens(n):
    D=[];T=[];O=[]
    for i,(f,up) in enumerate(F):
        d,r,u,w=rays(f,up); e1=nm(np.cross(d,[.0013,.0007,1.])); e2=np.cross(d,e1); A=[];L=[]
        for p in P:
            t=tax(d,r,u,p); a=(t*e1).sum(-1); b=(t*e2).sum(-1); A.append(np.stack([2*a*a,2*b*b,4*a*b],-1)); L.append(rd(f'{n}_f{i}_{p}'))
        A=np.stack(A,2); L=np.stack(L,-1); X=np.einsum('hwkp,hwcp->hwck',np.linalg.pinv(A),L)
        E=lambda a,b:(a[...,None]*b[...,None,:])[:,:,None]
        C=X[...,0,None,None]*E(e1,e1)+X[...,1,None,None]*E(e2,e2)+X[...,2,None,None]*(E(e1,e2)+E(e2,e1))
        D.append(d.reshape(-1,3));T.append(C.reshape(-1,3,3,3));O.append(w.ravel())
    return np.concatenate(D),np.concatenate(T),np.concatenate(O)
S={'s_twi':-6,'s_moon':30}
keep={}
for n in 's_multi s_preet s_twi s_moon'.split():
    d,C,w=tens(n); keep[n]=(d,C,w)
    e=math.radians(S.get(n,20)); a=math.radians(60); s=np.array([math.cos(e)*math.cos(a),math.cos(e)*math.sin(a),math.sin(e)])
    g=np.degrees(np.arccos(d@s)); az=(np.degrees(np.arctan2(d[:,1],d[:,0]))-60+180)%360-180
    v,V=np.linalg.eigh(C[:,1]); dop=(v[:,2]-v[:,1])/(v[:,2]+v[:,1]); q=nm(np.cross(d,s)); an=np.degrees(np.arccos(np.clip(abs((V[...,2]*q).sum(-1)),0,1)))
    o=[]
    for nme,k in(('左',az>0),('右',az<0)):
        m=k&(d[:,2]>.1)&(g>60)&(g<120); o.append(f'{nme}: ずれ 中央 {np.median(an[m]):.1f}° 最大 {an[m].max():.1f}° 割合 {dop[m].mean():.3f}/{dop[m].max():.3f}')
    zen=d[:,2]>.995; print(n,' '.join(o),'天頂の割合 %.3f'%dop[zen].mean())
# 空気
cam=lambda el,az:np.array([math.cos(math.radians(el))*math.cos(math.radians(az)),math.cos(math.radians(el))*math.sin(math.radians(az)),math.sin(math.radians(el))])
d,r,u,_=rays(cam(-30,160),(0,0,1),.5)
x=550/np.array([612.,549.,465.]); br=13.2e-6*(520/550)**4.08; dry=3.912/3e5-br; sr=br*x**4.08; sa=.9*dry*x**1.3; g=.6; DIP=.9586934
hg=lambda c:(1-g*g)/(4*math.pi*(1+g*g-2*g*c)**1.5)
def cmp(n,I,Qf):
    off=rd(n+'_off'); 
    if I is not None: print(n,'絶対値の比',(off.mean((0,1))/I.mean((0,1))).round(4))
    for p in P:
        a=rd(f'{n}_{p}'); R=Qf(tax(d,r,u,p)); m=(a.mean((0,1))/off.mean((0,1))); q=R.mean((0,1))/I.mean((0,1)); print('  ',n,p,'フィルター/なし',m.round(4),'答え',q.round(4))
sun=cam(40,60); c=d@-sun*1.0
# 光の進む向き −sun、散る向き −d → cos = d·sun
c=d@sun; I=np.stack([sr[k]*3/(16*math.pi)*(1+c*c)+sa[k]*hg(c) for k in range(3)],-1); I1=I
def q(t):
    s=nm(np.cross(d,sun)); return I+(np.stack([sr[k]*3/(16*math.pi)*DIP*(1-c*c) for k in range(3)],-1))*(2*(t*s).sum(-1)**2-1)[...,None]
print('太陽'); off=rd('a_sun_off')
for p in P:
    a=rd(f'a_sun_{p}'); R=q(tax(d,r,u,p)); K=(a/off)/(R/I); print('  a_sun',p,'画素ごとの比 平均',K.mean((0,1)).round(4),'答えの倍率',(R/I).mean((0,1)).round(3))
print('点光源'); pl=np.array([-300,40,420.])-[0,0,500]
TT=[];tm=500/-d[...,2]; tm=np.minimum(tm,1000.); n=400
tl=(d@pl); dp=np.linalg.norm(pl-tl[...,None]*d,axis=-1); a0=np.arctan2(-tl,dp); a1=np.arctan2(tm-tl,dp)
def integ(t0):
    o=0
    for i in range(n):
        th=a0+(a1-a0)*(i+.5)/n; t=tl+dp*np.tan(th); wi=nm(pl-t[...,None]*d); c=(d*wi).sum(-1); s=nm(np.cross(d,wi)); w=(a1-a0)/n/dp
        r2=np.linalg.norm(pl-t[...,None]*d,axis=-1)
        for k in(range(3)):
            e=np.exp(-(sr[k]+sa[k]+.1*dry*x[k])*(t+r2)); f=sr[k]*3/(16*math.pi)*(1+c*c)+sa[k]*hg(c)
            if t0 is not None: f=f+sr[k]*3/(16*math.pi)*DIP*(1-c*c)*(2*(t0*s).sum(-1)**2-1)
            z=np.zeros((N,N,3)); z[...,k]=w*e*f; o=o+z
    return o
I=integ(None); cmp('a_pt',I*1e9/(4*math.pi),lambda t:integ(t)*1e9/(4*math.pi))
print('空'); ds,Cs,ws=keep['s_multi']; up=ds[:,2]>0; ds,Cs,ws=ds[up],Cs[up],ws[up]
Is=np.trace(Cs,axis1=2,axis2=3)   # (n,3)
def sky(t):   # 偏りの分は双極子、残りは偏らない
    c=np.einsum('hwi,ni->hwn',d,ds); o=[]
    for k in range(3):
        iso=np.einsum('hwn,n->hw',(1+c*c)*3/(16*math.pi)*0+hg(c)*sa[k],Is[:,k]*ws)
        T=np.einsum('nij,n->ij',Cs[:,k],ws); J=np.trace(T)
        # 双極子: 向き t の成分 = 3/(8π)·t·T·t、残り (1−DIP) は等方
        if t is None: tt=np.einsum('hwi,ij,hwj->hw',d,T,d); ray=3/(8*math.pi)*DIP*(J-tt)+(1-DIP)*J*3/(16*math.pi)*0
        else: ray=2*3/(8*math.pi)*DIP*np.einsum('hwi,ij,hwj->hw',t,T,t)
        o.append(iso+sr[k]*ray+(1-DIP)*sr[k]*3/(16*math.pi)*np.einsum('hwn,n->hw',1+c*c,Is[:,k]*ws))
    return np.stack(o,-1)
# 倍率は、長さに依らない
off=rd('a_sky_off'); I=sky(None)
for p in P:
    a=rd(f'a_sky_{p}'); R=sky(tax(d,r,u,p)); print('  a_sky',p,'測った倍率',(a.mean((0,1))/off.mean((0,1))).round(4),'答え',(R.mean((0,1))/I.mean((0,1))).round(4))
print('粗い金属（描いた絵/数値積分）')
ds,Cs,ws=keep['s_multi']; up=ds[:,2]>0; ds,Cs=ds[up],Cs[up]; T=cKDTree(ds)   # 地平線の下の空は床に映らない
for n,al in(('r_4',.16),('r_15',.0225)):
    d,r,u,_=rays(cam(-35,160),(0,0,1),.5); sub=slice(2,None,9); dd=d[sub,sub]; M=20000
    u1=(np.arange(M)+.5)/M; u2=np.arange(M)*.6180339887498949%1; th=np.arctan(al*np.sqrt(u1/(1-u1))); ph=2*math.pi*u2; h=np.stack([np.sin(th)*np.cos(ph),np.sin(th)*np.sin(ph),np.cos(th)],-1)
    lam=lambda c:(-1+np.sqrt(1+al*al*(1/np.maximum(c,1e-6)**2-1)))/2
    wo=-dd; ci=wo@h.T; wi=2*ci[...,None]*h-wo[...,None,:]; ok=(wi[...,2]>0)&(ci>0)
    D_,I_=T.query(wi,k=4); wk=1/(D_+1e-4)**2; wk/=wk.sum(-1,keepdims=True); C=np.einsum('hwnq,hwnqkij->hwnkij',wk,Cs[I_],optimize=True)
    W_=ok*ci/(1+lam(wo[...,2])[...,None]+lam(wi[...,2]))/(wo[...,2][...,None]*h[:,2])
    s=nm(np.cross(h,wo[...,None,:])); po=np.cross(-wo[...,None,:],s); pin=np.cross(wi,s)
    for p in P:
        t=tax(d,r,u,p)[sub,sub][...,None,:]; R=np.zeros(dd.shape)
        for k in range(3):
            nn=[2.9+3.1j,2.9+2.9j,2.6+2.8j][k]; qv=np.sqrt(nn*nn-1+ci*ci); rs=(ci-qv)/(ci+qv); rp=(nn*nn*ci-qv)/(nn*nn*ci+qv)
            e=(rs*(t*s).sum(-1))[...,None]*s+(rp*(t*po).sum(-1))[...,None]*pin
            R[...,k]=(2*np.einsum('hwni,hwnij,hwnj->hwn',e.conj(),C[:,:,:,k],e,optimize=True).real*W_).mean(-1)
        print(n,p,'比',(rd(f'{n}_{p}')[sub,sub].mean((0,1))/R.mean((0,1))).round(4))
