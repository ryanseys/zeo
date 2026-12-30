# `Ractor.new { ... }` rebinds the block's `self` to the ractor, at run time.
#
# zeo used to refuse to compile a block that touched the enclosing object. Ruby
# compiles it: a receiverless call to a method of the enclosing class is a
# plain `NameError`, because `self` is a Ractor, which has no such method. It
# surfaces as `Ractor::RemoteError` at `#value`.
#
# What ruby 4.1 answers for an outer local or an `@ivar` is
# `test/gaps/ractor_a_block_reads_outer_locals.rb`.
Warning[:experimental] = false
# A ractor that aborts also prints `#<Thread:0x...> terminated with exception`
# on stderr, and the address makes that unpinnable in a golden.
Thread.report_on_exception = false

class Holder
  def initialize
    @n = 7
  end

  def cause_of
    yield.value
    "no raise"
  rescue Ractor::RemoteError => e
    [e.cause.class.to_s, e.cause.message]
  end

  def report
    p cause_of { Ractor.new { helper } }
  end

  def helper = "helped"
end

Holder.new.report

# `self` inside the block, and the two reflective reads ruby permits there.
r = Ractor.new { [self.class.to_s, Ractor.shareable?(self), instance_variables] }
p r.value

# A block that touches neither still runs, and its argument crosses.
p Ractor.new(3) { |n| n * 2 }.value

# The MAIN ractor is untouched: an ordinary ivar read of a shareable receiver
# is only an error from a non-main ractor.
p Holder.new.instance_variable_get(:@n)
FROZEN = Object.new.freeze
p FROZEN.instance_variables
__END__
["NameError", "undefined local variable or method 'helper' for an instance of Ractor"]
["Ractor", true, []]
6
7
[]
