# What each block of a multi-value `each` is handed: some methods pack the
# values into one Array, some pass them on as arguments, some keep the first.

def show(label)
  answer = begin
    yield.inspect
  rescue Exception => e
    "#{e.class}: #{e.message}"
  end
  puts "#{label}: #{answer.gsub(/0x\h+/, "0x")}"
end

class Multi
  include Enumerable
  def each
    yield 1, 2
    yield 3, 4, 5
    yield 6
    yield
    self
  end
end
multi = Multi.new

%i[select reject partition group_by sort_by map flat_map filter_map find_index
   count each_entry min_by uniq].each do |name|
  show(name) do
    seen = []
    answer = multi.send(name) { |x| seen << x; 1 }
    [seen, answer.equal?(multi) ? :self : answer]
  end
end
show(:to_a) { multi.to_a }
show(:drop_while) { seen = []; [multi.drop_while { |x| seen << x; true }, seen] }
show(:take_while) { seen = []; [multi.take_while { |x| seen << x; true }, seen] }
__END__
select: [[[1, 2], [3, 4, 5], 6, nil], [[1, 2], [3, 4, 5], 6, nil]]
reject: [[[1, 2], [3, 4, 5], 6, nil], []]
partition: [[[1, 2], [3, 4, 5], 6, nil], [[[1, 2], [3, 4, 5], 6, nil], []]]
group_by: [[[1, 2], [3, 4, 5], 6, nil], {1 => [[1, 2], [3, 4, 5], 6, nil]}]
sort_by: [[[1, 2], [3, 4, 5], 6, nil], [[1, 2], [3, 4, 5], 6, nil]]
map: [[1, 3, 6, nil], [1, 1, 1, 1]]
flat_map: [[1, 3, 6, nil], [1, 1, 1, 1]]
filter_map: [[1, 3, 6, nil], [1, 1, 1, 1]]
find_index: [[1], 0]
count: [[1, 3, 6, nil], 4]
each_entry: [[[1, 2], [3, 4, 5], 6, nil], :self]
min_by: [[[1, 2], [3, 4, 5], 6, nil], [1, 2]]
uniq: [[1, 3, 6, nil], [[1, 2]]]
to_a: [[1, 2], [3, 4, 5], 6, nil]
drop_while: [[], [[1, 2], [3, 4, 5], 6, nil]]
take_while: [[[1, 2], [3, 4, 5], 6, nil], [1, 3, 6, nil]]
