# A timeout is a number, or an object that answers `to_f`. A duration for
# `sleep` is a number, or an object that answers `divmod`.
def try
  p yield
rescue TypeError => e
  puts "#{e.class}: #{e.message}"
end

class Zero
  def to_f = 0.0
end

class Liar
  def to_f = "soon"
  def to_a = 1
end

queue = Queue.new
[Zero.new, Liar.new, "1", true, :a, [], 0r].each do |limit|
  try { queue.pop(timeout: limit) }
  try { Thread.new {}.tap(&:join).join(limit).class }
end
[Zero.new, true, "1", []].each { |time| try { sleep(time) } }

try { Queue.new(Liar.new) }
__END__
nil
Thread
TypeError: can't convert Liar into Float (Liar#to_f gives String)
TypeError: can't convert Liar into Float (Liar#to_f gives String)
TypeError: no implicit conversion of String into Float
TypeError: no implicit conversion of String into Float
TypeError: no implicit conversion of true into Float
TypeError: no implicit conversion of true into Float
TypeError: no implicit conversion of Symbol into Float
TypeError: no implicit conversion of Symbol into Float
TypeError: can't convert Array into Float
TypeError: can't convert Array into Float
nil
Thread
TypeError: can't convert Zero into time interval
TypeError: can't convert true into time interval
TypeError: can't convert String into time interval
TypeError: can't convert Array into time interval
TypeError: can't convert Liar into Array (Liar#to_a gives Integer)
