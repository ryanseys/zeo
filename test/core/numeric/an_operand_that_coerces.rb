# Any object with a `coerce` can stand on the right of a number.

def show(label)
  answer = begin
    yield.inspect
  rescue Exception => e
    "#{e.class}: #{e.message}"
  end
  puts "#{label}: #{answer.gsub(/0x\h+/, "0x")}"
end

class Money
  attr_reader :cents
  def initialize(cents) = @cents = cents
  def coerce(other) = [Money.new(other), self]
  %i[+ - * / % ** & | ^ div fdiv].each do |op|
    define_method(op) { |other| [op, cents, other.cents] }
  end
  def <=>(other) = 1
  def <(other) = :less
end
money = Money.new(3)
%i[+ - * / % ** & | ^ <=> < > div fdiv == divmod modulo].each do |op|
  show(op) { 1.send(op, money) }
  show(op) { 1.5.send(op, money) }
end
%i[+ - * / % ** & | ^ <=> div fdiv == divmod].each do |op|
  show(op) { 1.send(op, nil) }
  show(op) { (2**70).send(op, "a") }
end
__END__
+: [:+, 1, 3]
+: [:+, 1.5, 3]
-: [:-, 1, 3]
-: [:-, 1.5, 3]
*: [:*, 1, 3]
*: [:*, 1.5, 3]
/: [:/, 1, 3]
/: [:/, 1.5, 3]
%: [:%, 1, 3]
%: [:%, 1.5, 3]
**: [:**, 1, 3]
**: [:**, 1.5, 3]
&: [:&, 1, 3]
&: NoMethodError: undefined method '&' for an instance of Float
|: [:|, 1, 3]
|: NoMethodError: undefined method '|' for an instance of Float
^: [:^, 1, 3]
^: NoMethodError: undefined method '^' for an instance of Float
<=>: 1
<=>: 1
<: :less
<: :less
>: NoMethodError: undefined method '>' for an instance of Money
>: NoMethodError: undefined method '>' for an instance of Money
div: [:div, 1, 3]
div: NoMethodError: undefined method 'floor' for an instance of Array
fdiv: TypeError: can't convert Array into Float
fdiv: [:/, 1.5, 3]
==: false
==: false
divmod: NoMethodError: undefined method 'divmod' for an instance of Money
divmod: NoMethodError: undefined method 'divmod' for an instance of Money
modulo: [:%, 1, 3]
modulo: [:%, 1.5, 3]
+: TypeError: nil can't be coerced into Integer
+: TypeError: String can't be coerced into Integer
-: TypeError: nil can't be coerced into Integer
-: TypeError: String can't be coerced into Integer
*: TypeError: nil can't be coerced into Integer
*: TypeError: String can't be coerced into Integer
/: TypeError: nil can't be coerced into Integer
/: TypeError: String can't be coerced into Integer
%: TypeError: nil can't be coerced into Integer
%: TypeError: String can't be coerced into Integer
**: TypeError: nil can't be coerced into Integer
**: TypeError: String can't be coerced into Integer
&: TypeError: nil can't be coerced into Integer
&: TypeError: String can't be coerced into Integer
|: TypeError: nil can't be coerced into Integer
|: TypeError: String can't be coerced into Integer
^: TypeError: nil can't be coerced into Integer
^: TypeError: String can't be coerced into Integer
<=>: nil
<=>: nil
div: TypeError: nil can't be coerced into Integer
div: TypeError: String can't be coerced into Integer
fdiv: TypeError: nil can't be coerced into Integer
fdiv: TypeError: String can't be coerced into Integer
==: false
==: false
divmod: TypeError: nil can't be coerced into Integer
divmod: TypeError: String can't be coerced into Integer
