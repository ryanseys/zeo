# The receivers, index arguments and constant scopes of a multiple assignment
# run left to right BEFORE the right-hand side; the writes come after it.
$log = []
def t(name, value = nil)
  $log << name
  value
end

class Box
  attr_reader :got
  def initialize(name) = @name = name
  def x=(v)
    $log << "#{@name}.x="
    @got = v
  end
  def []=(*args)
    $log << "#{@name}[]="
    @got = args
  end
end

one, two = Box.new("one"), Box.new("two")
t(:recv, one).x, t(:recv2, two)[t(:i, 1), *t(:rest, [2, 3])] = t(:a, 10), t(:b, 20)
p $log, one.got, two.got

$log.clear
(t(:n1, one).x, t(:n2, two).x), *t(:n3, one).x = t(:rhs, [[1, 2], 3, 4])
p $log, one.got, two.got

# What the right-hand side or an earlier target reassigns does not move a
# target already chosen.
i = 0
list = [:a, :b]
i, list[i] = 1, :written
p i, list

first = list
list[0], list = :kept, nil
p first, list

row = [1, 2]
row[0], row[1] = row[1], row[0]
p row

# A constant scope that is a value.
mod = Module.new
mod::A, mod::B = :a, :b
p mod::A, mod::B

def scope(m)
  $log << :scope
  m
end
$log.clear
scope(mod)::C, *scope(mod)::D = t(:value, [1, 2, 3])
p $log, mod::C, mod::D

class Named; end
Named::E, ::TOP_LEVEL = 5, 6
p Named::E, TOP_LEVEL

runtime = Class.new
Holder = runtime
Holder::F, x = 7, 8
p runtime::F, x

begin
  5::A, y = 1, 2
rescue TypeError => e
  p e.message
end

# `for` and `rescue =>` take the same targets.
for mod::LOOP in [:only]; end
p mod::LOOP

holder = Box.new("for")
for holder&.x in [1, 2]; end
p holder.got
none = nil
for none&.x in [1, 2]; end

begin
  raise "scoped"
rescue => mod::ERR
end
p mod::ERR
begin
  raise "named"
rescue => Named::ERR
end
p Named::ERR
__END__
[:recv, :recv2, :i, :rest, :a, :b, "one.x=", "two[]="]
10
[1, 2, 3, 20]
[:n1, :n2, :n3, :rhs, "one.x=", "two.x=", "one.x="]
[3, 4]
2
1
[:written, :b]
[:kept, :b]
nil
[2, 1]
:a
:b
[:scope, :scope, :value]
1
[2, 3]
5
6
7
8
"5 is not a class/module"
:only
2
#<RuntimeError: scoped>
#<RuntimeError: named>
