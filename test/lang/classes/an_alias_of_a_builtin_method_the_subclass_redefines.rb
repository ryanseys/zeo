# `alias old name` followed by a new `name`: the old one is the built-in
# method, and it still works on an instance of the subclass.
class Doubling < Array
  alias plain_push push
  def push(*items) = plain_push(*items.map { |item| item * 2 })
end

list = Doubling.new
p list.push(1, 2), list.push(3).class

class Text < Hash
  alias store_as_given []=
  def []=(key, value)
    store_as_given(key.to_s, value)
  end
end

table = Text.new
table[:a] = 1
p table

class Filled < Array
  alias set_up initialize
  def initialize(size) = set_up(size, 0)
end
p Filled.new(3)

class Shout < String
  alias set_up initialize
  def initialize(text) = set_up(text.upcase)
end
p Shout.new("abc"), Shout.new("abc").class
__END__
[2, 4, 6]
Doubling
{"a" => 1}
[0, 0, 0]
"ABC"
Shout
