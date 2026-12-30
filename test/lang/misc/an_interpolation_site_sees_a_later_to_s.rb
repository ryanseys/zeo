# One `#{}` site meets values of many classes, and a `to_s` that changes.
3.times { |i|
  v = [5, :a, nil, Object, "s", 1.5, Class.new { def to_s = "c#{object_id && 1}" }.new][i * 2]
  puts "<#{v}>"
}
class A; def to_s = "a"; end
a = A.new
2.times { |i| puts "#{a}"; def a.to_s = "single" if i == 0 }
f = ->(x) { "#{x}" }
p f.(1), f.(a), f.(A), f.(A.new), f.(nil), f.(:x)
class A; def to_s = "late"; end
p f.(A.new), f.(a)
class Integer; def to_s = "int"; end
p f.(1)
__END__
<5>
<>
<s>
a
single
"1"
"single"
"A"
"a"
""
"x"
"late"
"single"
"int"
