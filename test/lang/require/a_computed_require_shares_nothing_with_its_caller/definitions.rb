def top_level_method = :top
LIMIT = 5
p self, Module.nesting, block_given?

class Limits
  def limit = LIMIT
end
p Limits.name, Limits.new.limit

each_twice = Object.new
def each_twice.each
  yield 1
  yield 2
end
each_twice.each { |x| p x }

Pair = Struct.new(:a, :b) do
  def sum = a + b
end
p Pair.new(1, 2).sum, Pair.name

module Nested
  Point = Struct.new(:x)
  Helpers = Module.new { def help = 1 }

  class Scaled < Point
    def twice = x * 2
  end

  class << self
    FACTOR = 3
    attr_accessor :config

    def with_factor
      yield FACTOR
    end
  end
end
p Nested::Scaled.new(4).twice, Nested::Point, Nested::Helpers
p Nested.with_factor { |f| f }

class Parent
  class Line
  end
end

# `Line` here is a new class. Only `Parent` owns the one it inherits from.
class Child < Parent
  class Line < Parent::Line
  end
  p Line, Line.superclass
end

class Wide < Struct.new(:a,
                        :b) # it's a comment with a quote
  def first = a
end
p Wide.new(1, 2).first
