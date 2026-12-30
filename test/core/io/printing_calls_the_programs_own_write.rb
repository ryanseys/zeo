# `puts`, `print`, `p`, `putc`, `<<` and `printf` all end in a `write`: the
# program's own where it has one, on `$stdout` or on a stream it reopened.
class Many
  def write(*parts)
    STDOUT.puts parts.inspect
    parts.size
  end
end

class One
  def write(part)
    STDOUT.puts "one #{part.inspect}"
    1
  end
end

class Own < Many
  def puts(*args) = STDOUT.puts("own puts #{args}")
end

[Many, One, Own].each do |klass|
  $stdout = klass.new
  puts
  puts 1, [2, ["x\n", []]], nil, ""
  print 1, "a"
  print
  p 5
  p
  putc "héé"
  putc 65
  printf("%d", 3)
  5.display
ensure
  $stdout = STDOUT
end

7.display(Many.new)
printf(Many.new, "%d", 4)

# `print` with nothing to print prints `$_`.
$_ = "last line\n"
print

# A `to_s` that writes does so between the arguments before and after it.
class Noisy
  def initialize(n) = @n = n

  def to_s
    $stdout.print "[#{@n}]"
    "<#{@n}>"
  end
end
print Noisy.new(5), Noisy.new(6), "\n"
$stdout.write Noisy.new(5), Noisy.new(6), "\n"
puts Noisy.new(5), [Noisy.new(6)]

def STDOUT.write(*parts)
  super("{", *parts, "}")
end
puts "one object's write"
STDOUT << "shovel" << 1
STDOUT.singleton_class.send(:remove_method, :write)
puts

class IO
  alias plain_write write
  def write(*parts) = plain_write("<", *parts, ">")
end
puts "every stream's write"
print "a", "b"
p :c
__END__
["\n"]
["1", "\n"]
["2", "\n"]
["x\n"]
["\n"]
["\n"]
[1]
["a"]
[nil]
["5", "\n"]
["h"]
["A"]
["3"]
[5]
one "\n"
one "1"
one "\n"
one "2"
one "\n"
one "x\n"
one "\n"
one "\n"
one 1
one "a"
one nil
one "5"
one "\n"
one "h"
one "A"
one "3"
one 5
own puts []
own puts [1, [2, ["x\n", []]], nil, ""]
[1]
["a"]
[nil]
["5", "\n"]
["h"]
["A"]
["3"]
[5]
[7]
["4"]
last line
[5]<5>[6]<6>
[5]<5>[6]<6>
[5]<5>
[6]<6>
{one object's write
}{shovel}{1}
<every stream's write
><a><b><:c
>
#@ nonl
