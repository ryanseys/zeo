# The stack check guards each thread's and each fiber's own stack, and a
# stack that raised once is usable again and raises again.
def down(n) = down(n + 1) + 1

def overflow
  down(0)
rescue SystemStackError => e
  [e.class, e.message]
end

p overflow
p overflow
p Thread.new { [overflow, overflow] }.value
p Fiber.new { [overflow, overflow] }.resume
p Thread.new { Fiber.new { overflow }.resume }.value

e = Enumerator.new { |y| y << overflow; y << 1 }
p e.next, e.next
p overflow

def blocks(n) = [n].each { |i| blocks(i + 1) }
begin
  blocks(0)
rescue SystemStackError => e
  p e.class
end
__END__
[SystemStackError, "stack level too deep"]
[SystemStackError, "stack level too deep"]
[[SystemStackError, "stack level too deep"], [SystemStackError, "stack level too deep"]]
[[SystemStackError, "stack level too deep"], [SystemStackError, "stack level too deep"]]
[SystemStackError, "stack level too deep"]
[SystemStackError, "stack level too deep"]
1
[SystemStackError, "stack level too deep"]
SystemStackError
