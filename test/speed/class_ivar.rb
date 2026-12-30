# An instance variable of a class, read from one of its own methods.
class Config
  @level = 3
  def self.level = @level
end

n = ARGV[0].to_i
i = sum = 0
while i < n
  sum += Config.level
  i += 1
end
p sum
