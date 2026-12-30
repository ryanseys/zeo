# ruby 4.1's `Ractor.new` isolates its block as `Ractor.shareable_proc` does:
# an outer local that nothing reassigns can be read when its value is
# shareable, and an ivar read of the ractor itself answers nil.
Warning[:experimental] = false
Thread.report_on_exception = false

outer = 5
p Ractor.new { outer }.value
list = [1]
begin
  Ractor.new { list }
rescue => e
  p e.class, e.message
end
changed = 1
changed += 1
begin
  Ractor.new { changed }
rescue => e
  p e.class, e.message
end
p Ractor.new(&proc { outer + 1 }).value

p Ractor.new { @n }.value
p Ractor.new { defined?(@n) }.value
p Ractor.new { instance_variable_get(:@n) }.value
def cause_of
  yield.value
rescue Ractor::RemoteError => e
  [e.cause.class, e.cause.message]
end
p cause_of { Ractor.new { @n = 3 } }
p cause_of { Ractor.new { instance_variable_set(:@n, 1) } }
__END__
5
Ractor::IsolationError
"cannot make a shareable Proc because it can refer to an unshareable instance of Array from variable 'list'"
Ractor::IsolationError
"cannot make a shareable Proc because the outer variable 'changed' may be reassigned."
6
nil
nil
nil
[Ractor::IsolationError, "can't modify instance variables of a shareable Ractor"]
[Ractor::IsolationError, "can't modify instance variables of a shareable Ractor"]
