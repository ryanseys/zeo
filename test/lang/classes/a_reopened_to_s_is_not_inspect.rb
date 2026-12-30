# Redefining a builtin's `to_s` leaves its `inspect` alone.
class Integer; def to_s(*) = "x"; end
puts [5].inspect
p 5
class Float; def to_s = "x"; end
p 1.5, [1.5]
class Array; def to_s = "arr"; end
p [1.5], [[]]
__END__
[5]
5
1.5
[1.5]
[1.5]
[[]]
