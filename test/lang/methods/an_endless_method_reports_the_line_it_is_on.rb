def where = puts(caller(1, 1)[0][/:(\d+):/, 1])
def u(x) = case x
           when 1
             where
             2
           when 3 then where
           when raise("a")
             1
           end
u(1)
u(3)
begin; u(4); rescue => e; puts e.backtrace[0][/:(\d+):/, 1]; end
def f(x) = begin
             where
             where
           end
f(1)

def g(x) = case x
           when 1
             x.to_s
           end
def h(x)
  x.to_s
rescue NameError,
       *[3]
  2
end
lines = []
TracePoint.new(:line) { lines << it.lineno }.enable { g(1); h(1) }
p lines
__END__
4
6
7
14
15
[30, 21, 24]
