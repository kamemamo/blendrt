"""段階 111: 50mm F0.7（プラナー型、8 枚）を設計する道具。

公開されている仕様（8 枚、F0.7、イメージサークル 27 mm、フィルムまで 5.3 mm）に合わせて、ダブルガウスの後ろに集光の玉を 2 枚足した
形を、ガラスと形をばらばらにした出発点から、F2 → F0.7 と少しずつ開けて探す。実物の設計値の写しではない。
使い方: python3 tools/lens_planar.py search <種> <秒> > 結果.txt（種を変えて何本か同時に）
        python3 tools/lens_planar.py table 結果.txt（いちばんよい行を src/lens.rs の表にする）
"""
import numpy as np,sys,time
G={"N-LAK14":((1.50781212,.318866829,1.14287213),(.00746098727,.0242024834,80.9565165)),
"N-LASF44":((1.78897105,.38675867,1.30506243),(.00872506277,.0308085023,92.7743824)),
"N-LASF31A":((1.96485075,.475231259,1.48360109),(.00982060155,.0344713438,110.739863)),
"SF6":((1.72448482,.390104889,1.04572858),(.0134871947,.0569318095,118.557185)),
"SF57":((1.81651371,.428893641,1.07186278),(.0143704198,.0592801172,121.419942)),
"N-SK16":((1.34317774,.241144399,.994317969),(.00704687339,.0229005,92.7508526))}
def ix(g,l):
    if g is None: return 1.0
    b,c=G[g]; l2=l*l; return (1+sum(p*l2/(l2-q) for p,q in zip(b,c)))**.5
LD,LF,LC=.5875618,.4861327,.6562725
def trace(c,t,gl,o,d,lam):
    # c,t: (B,n)  o,d: 3 つの (B,R)。戻り: o,d,罰,各面の高さ
    z=np.zeros((c.shape[0],1)); n1=1.0; pen=0; H=[]
    x,y,zz=o; dx,dy,dz=d
    for i,g in enumerate(gl):
        n2=ix(g,lam); ci=c[:,i:i+1]; s=(z-zz)/dz; x=x+dx*s; y=y+dy*s
        F=ci*(x*x+y*y); Q=dz-ci*(x*dx+y*dy); D=Q*Q-ci*F; pen=pen+np.maximum(.05-D,0); s=F/(Q+np.sqrt(np.maximum(D,.02)))
        x=x+dx*s; y=y+dy*s; w=dz*s; zz=z+w
        nx,ny,nz=-ci*x,-ci*y,1-ci*w; cs=dx*nx+dy*ny+dz*nz; mu=n1/n2; K=1-mu*mu*(1-cs*cs); pen=pen+np.maximum(.08-K,0)
        k=np.sqrt(np.maximum(K,.03))-mu*cs; dx,dy,dz=mu*dx+k*nx,mu*dy+k*ny,mu*dz+k*nz
        H.append((np.hypot(x,y),w)); n1=n2; z=z+t[:,i:i+1]
    return (x,y,zz),(dx,dy,dz),pen,H,z
def paraxial(c,t,gl,lam=LD):
    y=np.ones(c.shape[0]); nu=np.zeros(c.shape[0]); n1=1.
    for i,g in enumerate(gl):
        n2=ix(g,lam); nu=nu-y*(n2-n1)*c[:,i]; n1=n2
        if i<len(gl)-1: yl=y; y=y+nu/n2*t[:,i]
    return -1/nu,-y/nu   # 焦点距離, 後ろの焦点
def ep(c,t,gl,si):
    # 絞りの中心から前へ
    y=np.zeros(c.shape[0]); u=np.ones(c.shape[0])
    for i in range(si-1,-1,-1):
        n=ix(gl[i],LD); n0=ix(gl[i-1],LD) if i else 1.0
        y=y-u*t[:,i]; u=(n*u+y*(n-n0)*c[:,i])/n0
    return -y/u
def near(o,a,Do,ze):
    # 入射瞳から Do の距離・画角 a の点から、瞳の点 o へ向かう光。最初の面の少し前から始める
    d=[o[0],o[1]+Do*np.tan(a),Do+0*o[0]]; l=np.sqrt(d[0]**2+d[1]**2+d[2]**2); d=[q/l for q in d]; k=(ze+80)/d[2]
    return [o[0]-d[0]*k,o[1]-d[1]*k,o[2]-d[2]*k],d
def disk(n):
    r=np.sqrt((np.arange(n)+.5)/n); r=np.r_[r,1.0]; a=(np.arange(7)+.5)/7*np.pi-np.pi/2
    R,A=np.meshgrid(r,a); return (R*np.cos(A)).ravel(),(R*np.sin(A)).ravel()
PX,PY=disk(6)
FI=(0,5,9,13); WT=(1.,.7,.5,.3); VG=(1.,.92,.8,.66)
# 合わせる距離（mm。None = 無限遠）と重み。明るいレンズは、無限遠だけで合わせると、寄ったときに球面収差が大きく出る
DI=(None,2000.,1200.); WD=(.6,1.,1.)
class Des:
    def __init__(s,gl,si,f=50.): s.gl,s.si,s.f,s.n=gl,si,f,len(gl)
    def split(s,x):
        c=x[:,:s.n]/100; c=c.copy(); c[:,s.si]=0; t=np.c_[x[:,s.n:2*s.n-1],np.zeros(len(x))]; return c,t,x[:,-len(DI):]
    def res(s,x,fno):
        x=np.atleast_2d(x); c,t,df=s.split(x); f,bf=paraxial(c,t,s.gl); zl=t.sum(1); out=[(f-s.f)[:,None]*1.0]
        r=s.f/2/fno; ze=ep(c,t,s.gl,s.si)[:,None]
        for (j,Do),(a,w,v) in ((p,q) for p in enumerate(DI) for q in zip(FI,WT,VG)):
            w=w*WD[j]; zf=(zl+bf+df[:,j])[:,None]; a=np.radians(a); ref=None
            for lam,wl in ((LD,1.),(LF,.5),(LC,.5)):
                dy,dz=np.sin(a),np.cos(a); o=[PX*r*v+0*ze,PY*r*v+0*ze,ze+0*PX]; k=(ze+80)/dz; one=np.ones_like(o[0]); v3=(0*one,dy*one,dz*one)
                if Do: o,v3=near(o,a,Do,ze)
                else: o=[o[0],o[1]-dy*k,o[2]-dz*k]
                p,d,pen,H,_=trace(c,t,s.gl,o,v3,lam); q=(zf-p[2])/np.maximum(d[2],.15); X=p[0]+d[0]*q; Y=p[1]+d[1]*q
                if ref is None:
                    ref=Y.mean(1,keepdims=True); out.append((ref-s.f*np.tan(a))*(0 if Do else .1))
                    if a==0 and not Do: H0=H
                e=np.concatenate([X,Y-ref],1)*w*wl*20/len(PX)**.5
                out.append(e); out.append(pen*20)
        # 縁の厚み・間隔（軸上の光の通る高さで）
        for i in range(s.n-1):
            h0,h1=H0[i][0].max(1),H0[i+1][0].max(1); h=np.maximum(h0,h1)*1.04
            sg=lambda j:np.where(1-(c[:,j]*h)**2>.02,c[:,j]*h*h/(1+np.sqrt(np.maximum(1-(c[:,j]*h)**2,.02))),c[:,j]*h*h*.9)
            e=t[:,i]+sg(i+1)-sg(i); out.append(3*np.minimum(e-(1.2 if s.gl[i] else .3),0)[:,None])
            lo,hi=(2.5,24) if s.gl[i] else (.4,22); out.append(3*(np.minimum(t[:,i]-lo,0)+np.maximum(t[:,i]-hi,0))[:,None])
        out.append(2*(np.minimum(bf+df[:,0]-5.3,0))[:,None]); out.append(.3*np.maximum(zl-150,0)[:,None]); out.append(1e-3*x[:,:s.n])
        return np.nan_to_num(np.concatenate(out,1),nan=1e2,posinf=1e2,neginf=-1e2).clip(-1e3,1e3)
    def lm(s,x,fno,it):
        mu=1e-2; r=s.res(x,fno)[0]; C=r@r
        for k in range(it):
            h=np.where(np.arange(len(x))<s.n,1e-4,1e-4); J=(s.res(x+np.diag(h),fno)-r).T/h; A=J.T@J; g=J.T@r; ok=False
            for _ in range(8):
                dx=np.linalg.solve(A+mu*np.diag(np.diag(A)+1e-3),-g); xn=x+dx; rn=s.res(xn,fno)[0]; Cn=rn@rn
                if Cn<C: ok=True; break
                mu*=4
            if not ok: break
            imp=(C-Cn)/C; x,r,C=xn,rn,Cn; mu=max(mu/5,1e-9)
            if imp<1e-5: break
        return x,C
    def rms(s,x,fno,j=0):
        c,t,df=s.split(x[None]); f,bf=paraxial(c,t,s.gl); zf=t.sum(1)+bf+df[:,j]; Do=DI[j]; r=s.f/2/fno; ze=ep(c,t,s.gl,s.si)[0]; o_=[]
        for a,v in zip(FI,VG):
            a=np.radians(a); P=[]
            for lam in (LD,LF,LC):
                k=(ze+80)/np.cos(a); one=np.ones((1,len(PX))); o,v3=(PX*r*v*one,PY*r*v*one-np.sin(a)*k,(ze-np.cos(a)*k)*one),(0*one,np.sin(a)*one,np.cos(a)*one)
                if Do: o,v3=near((PX*r*v*one,PY*r*v*one,ze*one),a,Do,ze)
                p,d,pen,H,_=trace(c,t,s.gl,o,v3,lam)
                q=(zf-p[2])/d[2]; P.append(np.c_[(p[0]+d[0]*q)[0],(p[1]+d[1]*q)[0]])
            P=np.concatenate(P); o_.append(np.sqrt(((P-P.mean(0))**2).sum(1).mean()))
        return np.round(o_,4),float(f[0]),float((bf+df[:,j])[0]),float(t.sum())
HI=["N-LASF44","N-LASF31A","N-LAK14"]; FL=["SF6","SF57"]
def start(rng):
    p=lambda:HI[rng.integers(3)] ; q=lambda:FL[rng.integers(2)]
    gl=[p(),None,p(),q(),None,None,q(),p(),None,p(),None,p(),None,p(),None]
    R=np.array([75,400,45,300,28,np.inf,-32,150,-52,140,-95,60,300,32,90.])
    t=np.array([12,.5,14,3.5,11,11,3.5,17,.5,10,.5,11,.5,11])
    c=100/R; c=c+rng.normal(size=15)*.35*(np.abs(c)>0); t=t*(1+.2*rng.normal(size=14)); return gl,np.r_[c,t,0.]
def table(path):
    ln=min((l for l in open(path) if l.count("|")==3),key=lambda l:float(l.split("|")[0])).split("|"); gl=eval(ln[2]); x=np.array(eval(ln[3],{"np":np}))
    D=Des(gl,5); c,t,df=D.split(x[None]); f,bf=paraxial(c,t,gl); ze=ep(c,t,gl,5)[0]; r=50/1.4; ap=np.zeros(D.n)
    for a,v in zip(FI,VG):
        a=np.radians(a); k=(ze+80)/np.cos(a); one=np.ones((1,len(PX)))
        H=trace(c,t,gl,(PX*r*v*one,PY*r*v*one-np.sin(a)*k,(ze-np.cos(a)*k)*one),(0*one,np.sin(a)*one,np.cos(a)*one),LD)[3]
        h=np.array([q[0].max() for q in H])
        if a==0: stop=h[5]
        ap=np.maximum(ap,h)
    print("#",[D.rms(x,.7,j) for j in range(len(DI))])
    for i in range(D.n):
        s=i==5; print(0 if s else round(100/x[i],4),round(float(t[0,i]),4) if i<D.n-1 else 0,0 if s else gl[i] or 1,round(2*(stop if s else ap[i]*1.01),2))
if __name__=="__main__" and sys.argv[1]=="table": table(sys.argv[2])
elif __name__=="__main__":
    sys.argv=sys.argv[1:]
    rng=np.random.default_rng(int(sys.argv[1])); T=time.time(); best=1e9
    # 無限遠だけで合わせた形（sys.argv[3] があればそのファイルの行）から始めて、距離を足して合わせ直す
    pool=[l.split("|") for l in open(sys.argv[3])] if len(sys.argv)>3 else None
    while time.time()-T<float(sys.argv[2]):
        if pool:
            p=pool[rng.integers(len(pool))]; gl=eval(p[2]); x=np.array(eval(p[3],{"np":np})); x=np.r_[x[:29]*(1+.03*rng.normal(size=29)),x[29:] if len(x)==29+len(DI) else [x[-1]+(2500./(q-50) if q else 0) for q in DI]]; st=((1.,15),(.8,20),(.7,60))
        else:
            gl,x=start(rng); x=np.r_[x[:-1],[2500./(q-50) if q else 0. for q in DI]]; st=((2.,25),(1.4,20),(1.,20),(.85,20),(.7,40))
        D=Des(gl,5)
        try:
            for fn,it in st:
                x,C=D.lm(x,fn,it)
                if fn==1. and C>120: break
            if fn==.7 and C<best:
                best=C; print("%.3f"%C,[D.rms(x,.7,j)[0].tolist() for j in range(len(DI))]+list(D.rms(x,.7)[1:]),gl,[float(v) for v in np.round(x,5)],sep="|",flush=True)
        except np.linalg.LinAlgError: pass
