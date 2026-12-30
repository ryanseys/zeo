# `chunk`, `slice_when` and their siblings walk only as far as they are asked,
# so an endless source works and a `break` leaves at once.

def show(label)
  answer = begin
    yield.inspect
  rescue Exception => e
    "#{e.class}: #{e.message}"
  end
  puts "#{label}: #{answer.gsub(/0x\h+/, "0x")}"
end

show(:chunk) { (1..).chunk { |x| x / 3 }.first(2) }
show(:chunk_reserved) { [1].chunk { :_foo }.to_a }
show(:chunk_alone) { [1, 2, 3, nil, 4].chunk { |x| x ? :_alone : nil }.to_a }
show(:slice_when) { (1..).slice_when { |a, b| b % 3 == 0 }.first(2) }
show(:chunk_while) { (1..).chunk_while { |a, b| b % 3 != 0 }.first(2) }
show(:slice_before) { (1..).slice_before { |a| a % 3 == 0 }.first(2) }
show(:slice_after) { (1..).slice_after(4).first(1) }
show(:both) { [1].slice_before(1) {} }
show(:both_after) { [1].slice_after(1) {} }
show(:neither) { [1].slice_before }
show(:shown) { [1, 2].chunk {} }
show(:broken) { (1..10).slice_when { true }.each { |x| break x } }
show(:lazy) { (1..).lazy.slice_when { |a, b| b % 3 == 0 }.first(2) }
__END__
chunk: [[0, [1, 2]], [1, [3, 4, 5]]]
chunk_reserved: RuntimeError: symbols beginning with an underscore are reserved
chunk_alone: [[:_alone, [1]], [:_alone, [2]], [:_alone, [3]], [:_alone, [4]]]
slice_when: [[1, 2], [3, 4, 5]]
chunk_while: [[1, 2], [3, 4, 5]]
slice_before: [[1, 2], [3, 4, 5]]
slice_after: [[1, 2, 3, 4]]
both: ArgumentError: wrong number of arguments (given 1, expected 0)
both_after: ArgumentError: both pattern and block are given
neither: ArgumentError: wrong number of arguments (given 0, expected 1)
shown: #<Enumerator: #<Enumerator::Generator:0x>:each>
broken: [1]
lazy: [[1, 2], [3, 4, 5]]
