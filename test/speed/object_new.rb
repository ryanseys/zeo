# `new` with an `initialize` that sets two instance variables.
class Node
  attr_reader :left

  def initialize(left, right)
    @left = left
    @right = right
  end
end

n = ARGV[0].to_i
i = 0
last = nil
while i < n
  last = Node.new(i, last && i)
  i += 1
end
p last&.left
