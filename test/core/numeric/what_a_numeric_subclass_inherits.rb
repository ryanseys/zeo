# The generic Numeric methods work through the few a subclass defines.

def show(label)
  answer = begin
    yield.inspect
  rescue Exception => e
    "#{e.class}: #{e.message}"
  end
  puts "#{label}: #{answer.gsub(/0x\h+/, "0x")}"
end

class Whole < Numeric
  attr_reader :v
  def initialize(v = 1) = @v = v
  def coerce(other) = [Whole.new(other), self]
  def raw(other) = other.is_a?(Whole) ? other.v : other
  %i[+ - * / %].each { |op| define_method(op) { |other| Whole.new(@v.send(op, raw(other))) } }
  %i[<=> == < >].each { |op| define_method(op) { |other| @v.send(op, raw(other)) } }
  def floor = @v.floor
  def inspect = "Whole(#{@v})"
end
number = Whole.new(-7)
%i[zero? positive? negative? nonzero? abs abs2 -@ +@ integer? real? real imag rect
   polar arg finite? infinite? i to_c dup clone].each { |name| show(name) { number.send(name) } }
%i[divmod div fdiv quo remainder modulo eql?].each { |name| show(name) { number.send(name, 2) } }

class Temp < Numeric
  def to_f = 1.5
end
show(:ceil) { Temp.new.ceil }
show(:Float) { Float(Temp.new) }
show(:sqrt) { Math.sqrt(Temp.new) }
__END__
zero?: false
positive?: false
negative?: true
nonzero?: Whole(-7)
abs: Whole(7)
abs2: Whole(49)
-@: Whole(7)
+@: Whole(-7)
integer?: false
real?: true
real: Whole(-7)
imag: 0
rect: [Whole(-7), 0]
polar: [Whole(7), 3.141592653589793]
arg: 3.141592653589793
finite?: true
infinite?: nil
i: (0-Whole(7)*i)
to_c: (Whole(-7)+0i)
dup: Whole(-7)
clone: Whole(-7)
divmod: [-4, Whole(1)]
div: -4
fdiv: TypeError: can't convert Whole into Float
quo: TypeError: can't convert Whole into Rational
remainder: Whole(-1)
modulo: Whole(1)
eql?: false
ceil: 2
Float: 1.5
sqrt: 1.224744871391589
