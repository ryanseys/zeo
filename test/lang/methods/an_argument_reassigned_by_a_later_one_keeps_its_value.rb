# Arguments are evaluated left to right and each is taken as it goes, so an
# argument that assigns a local cannot change what an earlier one passed.
# The values are heap strings where they can be: a call that passed the
# variable's storage instead would read the new value, and one that passed a
# bare copy of the bits would read a string the assignment had released.
def two(a, b) = p([a, b])
def key(a, k:, j: nil) = p([a, k, j])
def rest(*r) = p(r)

class Target
  def two(a, b) = p([a, b])
  def key(a, k:) = p([a, k])
  def []=(k, v)
    p [k, v]
  end
end

def fresh(s) = "#{s} #{s.size}"

a = fresh("one"); two(a, a = fresh("two"))
a = fresh("one"); two(a, begin; a = fresh("two"); end)
a = fresh("one"); two(a, a ? (a = nil) : 1)
a = fresh("one"); key(a, k: (a = fresh("two")))
a = fresh("one"); key(1, k: a, j: (a = fresh("two")))
a = fresh("one"); rest(a, a = fresh("two"), a = fresh("three"))
a = fresh("one"); rest(*[0], a, a = fresh("two"))
a = fresh("one"); p a, (a = fresh("two"))
a = fresh("one"); puts a, (a = nil), fresh("three")
a = fresh("one"); p((a..(a = fresh("two"))))

t = Target.new
a = fresh("one"); t.two(a, a = fresh("two"))
a = fresh("one"); t.key(a, k: (a = fresh("two")))
a = fresh("one"); t.send(:two, a, a = fresh("two"))
a = fresh("one"); t[a] = (a = fresh("two"))

i = 1
two(i, i += 1)
p i

def yielder
  a = fresh("one")
  yield a, (a = fresh("two"))
end
yielder { |x, y| p [x, y] }

# An argument that is itself an assignment passes the same storage, and every
# construct that binds a name counts as one.
a = fresh("one"); two(a = fresh("two"), a = fresh("three"))
a = fresh("one"); two(a, begin; raise "x"; rescue => a; 0; end)
a = fresh("one"); two(a, (for a in [fresh("two")] do end; 0))
a = fresh("one"); two(a, ((a, b = fresh("two"), 2); b))
a = fresh("one"); two(a, ({ a: fresh("two") } in { a: }))
a = [1]; p((a = [fresh("two")]).push(a = 5))
__END__
["one 3", "two 3"]
["one 3", "two 3"]
["one 3", nil]
["one 3", "two 3", nil]
[1, "one 3", "two 3"]
["one 3", "two 3", "three 5"]
[0, "one 3", "two 3"]
"one 3"
"two 3"
one 3

three 5
"one 3".."two 3"
["one 3", "two 3"]
["one 3", "two 3"]
["one 3", "two 3"]
["one 3", "two 3"]
[1, 2]
2
["one 3", "two 3"]
["two 3", "three 5"]
["one 3", 0]
["one 3", 0]
["one 3", 2]
["one 3", true]
["two 3", 5]
