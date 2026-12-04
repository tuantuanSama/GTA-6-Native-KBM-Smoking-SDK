from dataclasses import dataclass, field
from struct import unpack_from

@dataclass
class Node:
    name:str
    at:int
    kind:int
    val:object=None
    data_at:int=0
    end:int=0
    attributes:int=0
    children:list=field(default_factory=list)
    def find(self,name):
        return [c for c in self.children if c.name==name]
    def walk(self):
        yield self
        for c in self.children:
            yield from c.walk()
    def text(self):
        return self.children[0].val.split(b'\0',1)[0].decode('utf8') if self.children and self.children[0].kind==0xfd else self.val

def parse(b, width=8):
    if b[:8]!=b'RBF0\xfb\xff\x01\x00':
        raise ValueError('unsupported RBF')
    desc=[]; p=8; stack=[]; root=None
    def number(fmt):
        nonlocal p
        n=unpack_from(fmt,b,p)[0]
        p+=dict(H=2,I=4,Q=8,d=8)[''.join(fmt[1:])]
        return n
    while p<len(b):
        at=p; h=number('<H')
        if h==0xffff:
            stack.pop().end=p
            continue
        if h==0xfffd:
            sz=number('<I'); q=p; p+=sz
            n=Node('#data',at,0xfd,b[q:p],q,p)
            stack[-1].children.append(n)
            continue
        idx,typ=h&4095,h>>12
        if idx==len(desc):
            z=number('<H'); desc.append(b[p:p+z].decode('ascii')); p+=z
        if idx>=len(desc):raise ValueError((at,h,idx,len(desc),stack[-1].name))
        n=Node(desc[idx],at,typ)
        if stack:stack[-1].children.append(n)
        elif root is None:root=n
        else:raise ValueError('multiple roots')
        n.data_at=p
        if typ==0:
            n.attributes=unpack_from('<H',b,p+4)[0];p+=6
            stack.append(n)
        elif typ==1:
            n.val=number('<Q' if width==8 else '<I')
        elif typ in (2,3): n.val=typ==2
        elif typ==4:n.val=number('<d')
        elif typ==5:
            n.val=unpack_from('<3f',b,p); p+=12
        elif typ==6:
            sz=number('<H'); n.data_at=p; n.val=b[p:p+sz].decode('utf8');p+=sz
        else:raise ValueError((at,typ,n.name))
        if typ:n.end=p
    assert not stack and root and root.end==len(b)
    return root
