# `defined?(recv.m)` asks whether the call written there would reach a method.
class Account
  def initialize(n) = @n = n
  def ask(o) = defined?(o.balance)
  def ask_private(o) = defined?(o.secret)
  def ask_self = [defined?(self.secret), defined?(secret), defined?(self.balance)]
  def self.ask(o) = defined?(o.balance)

  protected def balance = @n
  private def secret = 1
end
one = Account.new(1)
p one.ask(Account.new(2)), one.ask_private(Account.new(2)), one.ask_self
p Account.ask(one), defined?(one.balance), defined?(one.secret)

# `respond_to_missing?` is asked, whatever its visibility and wherever it is
# defined.
class Ghost
  private def respond_to_missing?(name, all) = (p [name, all]; name == :yes)
end
p defined?(Ghost.new.yes), defined?(Ghost.new.no)
single = Object.new
def single.respond_to_missing?(name, all) = true
p defined?(single.anything)

# The receiver runs when the answer is read, and only then.
def loud = (puts "loud"; self)
defined?(loud.foo)
p((defined?(loud.foo)))
p defined?(loud.loud)
__END__
"method"
nil
[nil, "method", "method"]
nil
nil
nil
[:yes, false]
[:no, false]
"method"
nil
"method"
loud
nil
loud
nil
