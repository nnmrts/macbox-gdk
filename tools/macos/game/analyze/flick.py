"""flick.py DIR: in a burst (from burst.sh), the pixels that jump and come back
(A, B, A) between consecutive shots; writes DIR/heat.png (red: more than once)."""
import glob
import sys

from PIL import Image
d=sys.argv[1]; files=sorted(glob.glob(d+'/[0-9][0-9].png'))
W,H=640,360
fr=[Image.open(f).convert('L').resize((W,H),Image.BILINEAR) for f in files]
px=[list(f.getdata()) for f in fr]
n=len(px); T=40  # jump threshold (0-255)
spike=[0]*(W*H); move=[0]*(W*H)
per=[]
for t in range(1,n-1):
    a,b,c=px[t-1],px[t],px[t+1]; k=0
    for i in range(W*H):
        if abs(b[i]-a[i])>T and abs(b[i]-c[i])>T and abs(c[i]-a[i])<T/2:
            spike[i]+=1; k+=1
        elif abs(b[i]-a[i])>T: move[i]+=1
    per.append(k)
print('frames',n,'spike pixels per frame:',per)
tot=sum(1 for s in spike if s); print('pixels that spiked at least once:',tot,'of',W*H)
# heatmap over the first frame
img=fr[0].convert('RGB')
pp=img.load()
for i,s in enumerate(spike):
    if s: pp[i%W,i//W]=(255,0,0) if s>1 else (255,200,0)
img.resize((1280,720)).save(d+'/heat.png')
# bounding boxes of dense spike areas in an 8x8 grid
cells={}
for i,s in enumerate(spike):
    if s: cells[(i%W//40,i//W//40)]=cells.get((i%W//40,i//W//40),0)+s
print('top cells (x,y in 40px of 640x360): ', sorted(cells.items(),key=lambda x:-x[1])[:10])
