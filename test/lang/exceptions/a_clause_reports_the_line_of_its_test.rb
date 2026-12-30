class R; def self.===(o) = raise("no"); end
class Q < StandardError; end
def lines
  yield
rescue => e
  puts e.backtrace.map { it[/:(\d+):/, 1] }.first(3).join(" ")
end
def where = puts(caller(1, 1)[0][/:(\d+):/, 1])
def s
  yield
rescue ArgumentError,
       Q,
       R
  1
end
lines { s { raise "u" } }
def t
  yield
rescue Q then 0
rescue *[Q,
         R]
  1
rescue
  2
end
lines { t { raise "u" } }
def u(x) = case x
           in [1,
               R] then 1
           in { a: R }
             2
           in Integer |
              R => y
             3
           end
lines { u([1, 2]) }
lines { u({ a: 1 }) }
lines { u("s") }
def v(x)
  case x
  when 1,
       ->(o) { o == 2 },
       :c then where
  when *[3], (where; 4) then where
  else where end
  where
end
v(1); v(2); v(:c); v(3); v(4); v(5)
def w(x)
  case x when 1 then where
         when 2 then where end; where
end
w(1); w(2); w(3)
lines { case 1
        when Undefined
          1
        end }
def z(x)
  case x
  in Integer unless where
    1
  in String => q unless raise("g")
    1
  end
end
z(1)
begin; z(""); rescue => e; puts e.backtrace[0][/:(\d+):/, 1]; end
__END__
1 11 16
1 20 26
1 29 36
1 30 37
1 33 38
43
46
43
46
43
46
44
46
44
44
46
44
45
46
50
51
51
51
51
55 4 54
60
62
