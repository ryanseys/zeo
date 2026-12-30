# The constructors: what they accept, what they answer and how they end.

def show(label)
  answer = begin
    yield.inspect
  rescue Exception => e
    "#{e.class}: #{e.message}"
  end
  puts "#{label}: #{answer.gsub(/0x\h+/, "0x")}"
end

show(:produce_size) { Enumerator.produce(1, size: 3) { |x| x + 1 }.size }
show(:produce_endless) { Enumerator.produce(1) { |x| x + 1 }.size }
show(:produce_bare) { Enumerator.produce(1) }
show(:produce_unknown) { Enumerator.produce(1, foo: 3) {} }
show(:produce_seedless) { Enumerator.produce { |x| x.to_i + 1 }.first(3) }
show(:produce_extra) { Enumerator.produce(1, 2) {} }
show(:new_bad_size) { Enumerator.new("a") {} }
show(:new_callable) { Enumerator.new(-> { 42 }) {}.size }
show(:new_bare) { Enumerator.new }
show(:product) { Enumerator.product(1.., [1, 2]).first(3) }
show(:product_empty) { Enumerator.product([1], [], 1..).size }
show(:product_endless) { Enumerator.product([1], 1..).size }
show(:product_unknown) { Enumerator.product([1], foo: 1) }
show(:product_each) { Enumerator::Product.new([1, 2], [3]).each {} }
show(:product_refused) { Enumerator.product(1).to_a }
show(:chain_each) { ([1].each + [2]).each {} }
show(:chain_size) { ([1].each + [2]).size }
show(:chain_recursive) { a = []; e = [1].each + a; a << e; e.inspect.tap { a.clear } }
show(:each_args) { [1, 2, 3].to_enum(:each_slice).each(2).to_a }
show(:each_more_args) { [1, 2, 3].each_slice(2).each(3) }
show(:with_index_bad) { [1].each.with_index("a") {} }
show(:with_index_float) { [1].each.with_index(2.5).to_a }
rewound = Object.new
def rewound.each = yield(1)
def rewound.rewind = puts("rewind")
show(:rewind) { e = rewound.to_enum; e.next; e.rewind.next }
__END__
produce_size: 3
produce_endless: Infinity
produce_bare: ArgumentError: no block given
produce_unknown: ArgumentError: unknown keyword: :foo
produce_seedless: [1, 2, 3]
produce_extra: ArgumentError: wrong number of arguments (given 2, expected 0..1)
new_bad_size: TypeError: no implicit conversion of String into Integer
new_callable: 42
new_bare: ArgumentError: tried to create Proc object without a block
product: [[1, 1], [1, 2], [2, 1]]
product_empty: 0
product_endless: Infinity
product_unknown: ArgumentError: unknown keyword: :foo
product_each: #<Enumerator::Product: [[1, 2], [3]]>
product_refused: NoMethodError: undefined method 'each_entry' for an instance of Integer
chain_each: #<Enumerator::Chain: [#<Enumerator: [1]:each>, [2]]>
chain_size: 2
chain_recursive: "#<Enumerator::Chain: [#<Enumerator: [1]:each>, [#<Enumerator::Chain: ...>]]>"
each_args: [[1, 2], [3]]
each_more_args: #<Enumerator: [1, 2, 3]:each_slice(2, 3)>
with_index_bad: TypeError: no implicit conversion of String into Integer
with_index_float: [[1, 2]]
rewind
rewind: 1
